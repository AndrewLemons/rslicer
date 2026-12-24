//! One MQTT connection: requests the status, keeps it up to date and runs commands.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};

use super::command::{self, Message};
use super::model::Model;
use super::mqtt::{Mqtt, Packet};
use super::state::State;
use crate::error::{Error, Result, excerpt};
use crate::net::Stream;
use crate::printer::{Command, PrintOptions};
use crate::safety;
use crate::status::{PrintId, StatusSink};

#[derive(Debug, Clone)]
pub struct Timing {
    /// Until the printer has reported its state for the first time.
    pub first_report: Duration,
    /// How long the outcome of a command is awaited.
    pub reply: Duration,
    /// How long a print may take to begin after the printer got the job.
    pub start: Duration,
    /// Silence before the connection counts as lost; a ping goes out after half of it.
    pub idle: Duration,
    /// Printers report every second, some of them faster than anyone reads.
    pub publish: Duration,
}

pub const TIMING: Timing = Timing {
    first_report: Duration::from_secs(10),
    reply: Duration::from_secs(5),
    start: Duration::from_secs(30),
    idle: Duration::from_secs(30),
    publish: Duration::from_millis(500),
};

pub enum Request {
    Version,
    Command(Command),
    /// Only while this print is running.
    CommandOn(PrintId, Command),
    Print {
        path: String,
        member: String,
        options: PrintOptions,
    },
}

pub struct Order {
    pub request: Request,
    pub reply: oneshot::Sender<Result<Value>>,
}

/// A command that was sent and whose outcome is not known yet.
struct Pending {
    sequence: String,
    packet: u16,
    acknowledged: bool,
    deadline: Instant,
    goal: Goal,
    reply: oneshot::Sender<Result<Value>>,
}

pub struct Session<S> {
    mqtt: Mqtt<S>,
    topic: String,
    model: Model,
    state: State,
    timing: Timing,
    sequence: u32,
    pending: Vec<Pending>,
}

/// What completes an order.
#[derive(Clone, Copy, PartialEq)]
enum Goal {
    /// The answer itself is wanted.
    Answer,
    /// Any sign that the printer accepted the command.
    Accepted,
    /// The print really began. Firmware is known to answer "success" to a job that it then ignores. Holds the
    /// error that was shown before, to recognise a new one.
    Printing { error: u64 },
}

/// Codes of "MQTT command verification failed".
const NOT_SIGNED: [u64; 2] = [84_033_543, 84_033_547];

impl<S: Stream> Session<S> {
    pub async fn start(mut mqtt: Mqtt<S>, serial: &str, model: Model, timing: Timing) -> Result<Self> {
        mqtt.subscribe(&format!("device/{serial}/report")).await?;
        // Other programs read the same reports, so numbers must not collide with theirs.
        let sequence = 100_000 + uuid::Uuid::new_v4().as_fields().0 % 1_000_000_000;
        let topic = format!("device/{serial}/request");
        let mut session =
            Self { mqtt, topic, model, state: State::new(model), timing, sequence, pending: Vec::new() };
        session.publish(("info", json!({"command": "get_version"}))).await?;
        session.publish(("pushing", json!({"command": "pushall", "version": 1, "push_target": 1}))).await?;
        Ok(session)
    }

    async fn publish(&mut self, (section, mut message): Message) -> Result<(String, u16)> {
        self.sequence = self.sequence.wrapping_add(1);
        let sequence = self.sequence.to_string();
        message["sequence_id"] = sequence.clone().into();
        let mut payload = serde_json::Map::new();
        payload.insert(section.to_owned(), message);
        let packet = self.mqtt.publish(&self.topic, Value::Object(payload).to_string().as_bytes()).await?;
        Ok((sequence, packet))
    }

    /// Runs until the connection ends. Orders are taken once the state of the printer is known, because the
    /// right message depends on it.
    pub async fn run(&mut self, sink: &StatusSink, orders: &mut mpsc::Receiver<Order>) -> Result<()> {
        let started = Instant::now();
        let mut heard = started;
        let mut pinged = false;
        let mut published: Option<Instant> = None;
        let mut changed = false;
        let mut open = true;
        loop {
            let known = self.state.known;
            let silent = if pinged { self.timing.idle } else { self.timing.idle / 2 };
            let publish_at = published.map_or(started, |last| last + self.timing.publish);
            let reply_at = self.pending.iter().map(|pending| pending.deadline).min();
            tokio::select! {
                packet = self.mqtt.next() => {
                    (heard, pinged) = (Instant::now(), false);
                    match packet? {
                        Packet::Message(message) => changed |= self.receive(&message),
                        Packet::Acknowledged(id) => {
                            self.pending.iter_mut().filter(|sent| sent.packet == id).for_each(|sent| sent.acknowledged = true);
                        }
                        Packet::Subscribed { accepted: false } => {
                            return Err(Error::Unauthorized("the printer refused to report its status".into()));
                        }
                        Packet::Subscribed { .. } | Packet::Other => {}
                    }
                }
                () = sleep_until(publish_at), if changed && known => {
                    sink.publish(self.state.status.clone());
                    (published, changed) = (Some(Instant::now()), false);
                }
                order = orders.recv(), if known && open => match order {
                    Some(order) => self.execute(order).await?,
                    None => open = false,
                },
                () = sleep_until(reply_at.unwrap_or(started)), if reply_at.is_some() => self.expire(),
                () = sleep_until(heard + silent) => {
                    if pinged {
                        return Err(Error::Timeout(self.timing.idle));
                    }
                    self.mqtt.ping().await?;
                    pinged = true;
                }
                () = sleep_until(started + self.timing.first_report), if !known => {
                    return Err(Error::Timeout(self.timing.first_report));
                }
            }
        }
    }

    pub async fn close(self) {
        self.mqtt.disconnect().await;
    }

    async fn execute(&mut self, Order { request, reply }: Order) -> Result<()> {
        let message = match &request {
            Request::Version => Ok(("info", json!({"command": "get_version"}))),
            Request::Command(command) => command::check(command, &self.state)
                .and_then(|()| command::build(command, &self.state, self.model)),
            Request::CommandOn(print, command) => safety::check_print(print, &self.state.status)
                .and_then(|()| command::check(command, &self.state))
                .and_then(|()| command::build(command, &self.state, self.model)),
            Request::Print { path, member, options } => safety::check_start(self.state.status.activity)
                .map(|()| command::project(path, &self.model.file_url(path), member, options)),
        };
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                let _ = reply.send(Err(error));
                return Ok(());
            }
        };
        if let Some(message) = command::second_light(&message) {
            self.publish(message).await?;
        }
        let (sequence, packet) = self.publish(message).await?;
        let (goal, limit) = match request {
            Request::Version => (Goal::Answer, self.timing.reply),
            Request::Command(_) | Request::CommandOn(..) => (Goal::Accepted, self.timing.reply),
            Request::Print { .. } => (Goal::Printing { error: self.state.print_error }, self.timing.start),
        };
        let deadline = Instant::now() + limit;
        self.pending.push(Pending { sequence, packet, acknowledged: false, deadline, goal, reply });
        Ok(())
    }

    /// Reads one report and returns whether it may have changed the status.
    fn receive(&mut self, message: &[u8]) -> bool {
        let report: Value = match serde_json::from_slice(message) {
            Ok(report) => report,
            Err(error) => {
                // One broken message is no reason to give up; the next ones carry the same values.
                tracing::debug!(%error, "ignored a report that is not JSON");
                return false;
            }
        };
        let mut changed = false;
        for (section, content) in report.as_object().into_iter().flatten() {
            if section == "print" && content["command"] == "push_status" {
                self.state.apply(content);
                self.confirm_prints();
                changed = true;
                continue;
            }
            if section == "info"
                && let Some(version) = firmware(content)
            {
                self.state.status.firmware = Some(version);
                changed = true;
            }
            let sequence = match &content["sequence_id"] {
                Value::String(sequence) => sequence.clone(),
                Value::Number(sequence) => sequence.to_string(),
                _ => continue,
            };
            // The command itself is echoed by some models; only answers have a result.
            let found = self.pending.iter().position(|sent| {
                sent.sequence == sequence
                    && (sent.goal == Goal::Answer
                        || content.get("result").is_some()
                        || refusal(content).is_some())
            });
            if let Some(index) = found {
                let refused = refusal(content);
                if refused.is_none() && matches!(self.pending[index].goal, Goal::Printing { .. }) {
                    continue;
                }
                let sent = self.pending.swap_remove(index);
                let _ = sent.reply.send(refused.map_or_else(|| Ok(content.clone()), Err));
            }
        }
        changed
    }

    /// Completes print orders once the printer shows that it works on them, or why it does not.
    fn confirm_prints(&mut self) {
        let shown = self.state.print_error;
        let begun = self.state.status.activity.is_busy();
        while let Some(index) = self.pending.iter().position(
            |sent| matches!(sent.goal, Goal::Printing { error } if begun || (shown != 0 && shown != error)),
        ) {
            let sent = self.pending.swap_remove(index);
            let code = || Error::Rejected(format!("error {:04X}-{:04X}", shown >> 16, shown & 0xffff));
            let _ = sent.reply.send(if begun { Ok(Value::Null) } else { Err(code()) });
        }
    }

    fn expire(&mut self) {
        let now = Instant::now();
        while let Some(index) = self.pending.iter().position(|sent| sent.deadline <= now) {
            let sent = self.pending.swap_remove(index);
            let outcome = if sent.goal == Goal::Answer || !sent.acknowledged {
                Err(Error::Timeout(self.timing.reply))
            } else if self.state.status.commands_locked {
                Err(Error::SignedCommandsRequired)
            } else if sent.goal != Goal::Accepted {
                Err(Error::Rejected(
                    "it received the job but did not begin to print. Check its screen and memory card, and that \
                     \"LAN Only Mode\" and \"Developer Mode\" are on in its network settings"
                        .into(),
                ))
            } else {
                // Many commands are never answered. The printer has it, which is all that can be known.
                Ok(Value::Null)
            };
            let _ = sent.reply.send(outcome);
        }
    }
}

fn refusal(answer: &Value) -> Option<Error> {
    let reason = answer["reason"].as_str().unwrap_or_default();
    let code = answer["err_code"].as_u64();
    if code.is_some_and(|code| NOT_SIGNED.contains(&code))
        || reason.to_ascii_lowercase().contains("verify failed")
    {
        return Some(Error::SignedCommandsRequired);
    }
    let result = answer["result"].as_str()?;
    if !result.to_ascii_lowercase().starts_with("fail") {
        return None;
    }
    Some(Error::Rejected(match (reason, code) {
        ("", None) => "the command failed".into(),
        ("", Some(code)) => format!("error {code:08X}"),
        (reason, _) => excerpt(reason),
    }))
}

/// The version of the module that carries the firmware as a whole.
pub fn firmware(info: &Value) -> Option<String> {
    let module = info["module"].as_array()?.iter().find(|module| module["name"] == "ota")?;
    module["sw_ver"].as_str().map(crate::status::device_text)
}

/// Runs a single order on a connection of its own.
pub async fn once<S: Stream>(mut session: Session<S>, request: Request) -> Result<Value> {
    let (sender, mut orders) = mpsc::channel(1);
    let (reply, answer) = oneshot::channel();
    // Cannot fail: the channel is new and has room.
    let _ = sender.try_send(Order { request, reply });
    let sink = StatusSink::default();
    let outcome = tokio::select! {
        answer = answer => answer.unwrap_or_else(|_| Err(Error::Disconnected("the command was lost".into()))),
        ended = session.run(&sink, &mut orders) => Err(ended.err().unwrap_or(Error::Cancelled)),
    };
    let _ = timeout(Duration::from_secs(2), session.close()).await;
    outcome
}

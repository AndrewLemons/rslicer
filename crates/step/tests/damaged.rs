//! Files that were changed at random must not end in a panic or take long. Set `SECONDS` for a longer search, `FILES` for
//! other files to start from and `SEED` to continue elsewhere.

use std::path::Path;
use std::time::{Duration, Instant};

use rslicer_mesh::Monitor;
use rslicer_step::{Quality, Step};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, count: usize) -> usize {
        (self.next() % count.max(1) as u64) as usize
    }
}

/// Where numbers and references are, with their ends.
fn tokens(data: &[u8]) -> Vec<[usize; 2]> {
    let is_part = |c: u8| c.is_ascii_alphanumeric() || b"#.-+_*$".contains(&c);
    let mut all = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let end = at + data[at..].iter().take_while(|c| is_part(**c)).count();
        if end > at {
            all.push([at, end]);
        }
        at = end + 1;
    }
    all
}

fn damage(data: &[u8], tokens: &[[usize; 2]], random: &mut Random) -> Vec<u8> {
    let mut out = data.to_vec();
    let mut changes: Vec<usize> = (0..1 + random.below(4)).map(|_| random.below(tokens.len())).collect();
    changes.sort_unstable();
    changes.dedup();
    for index in changes.into_iter().rev() {
        let [start, end] = tokens[index];
        let other = tokens[random.below(tokens.len())];
        let new: Vec<u8> = match random.below(8) {
            // Most changes keep the syntax, as others are found out at once.
            0..=3 => data[other[0]..other[1]].to_vec(),
            4 => {
                let numbers = ["0.", "-1.", "1.E300", "1.E-300", "1.E6", "-1.E5", "3", "1000000000", "0.5"];
                numbers[random.below(numbers.len())].into()
            }
            5 => [&b"*"[..], b"$", b"()", b"", b".F.", b"(1.,2.)"][random.below(6)].to_vec(),
            6 => {
                // The next number of the same kind.
                let mut text = data[start..end].to_vec();
                if let Some(digit) = text.iter_mut().rev().find(|c| c.is_ascii_digit()) {
                    *digit = b'0' + random.below(10) as u8;
                }
                text
            }
            _ => vec![random.next() as u8; random.below(3)],
        };
        out.splice(start..end, new);
    }
    if random.below(50) == 0 {
        out.truncate(random.below(data.len()));
    }
    out
}

#[test]
fn damaged_files_do_no_harm() {
    let number = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let time = Duration::from_secs(number("SECONDS", 3));
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let folder = std::env::var_os("FILES").map_or(own, Into::into);
    let read = |entry: std::io::Result<std::fs::DirEntry>| {
        let path = entry.unwrap().path();
        (path.is_file() && path.metadata().unwrap().len() < 1 << 20).then(|| std::fs::read(&path).unwrap())
    };
    let files: Vec<Vec<u8>> = std::fs::read_dir(folder).unwrap().filter_map(read).collect();
    let all: Vec<_> = files.iter().map(|data| tokens(data)).collect();
    let seed = number("SEED", 1);
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let start = Instant::now();
    let (mut count, mut read, mut slowest) = (0, 0, Duration::ZERO);
    while start.elapsed() < time {
        let index = random.below(files.len());
        let data = damage(&files[index], &all[index], &mut random);
        let begin = Instant::now();
        // Left behind for a closer look after a crash.
        let copy = std::env::var_os("KEEP");
        if let Some(copy) = &copy {
            std::fs::write(copy, &data).unwrap();
        }
        let quality = Quality { deflection: 0.05, ..Quality::default() };
        let result = Step::open(&data, Monitor::NONE).and_then(|step| step.mesh(&quality, Monitor::NONE));
        if let Ok(model) = result {
            read += 1;
            for body in model.parts.iter().flat_map(|part| &part.bodies) {
                assert!(body.color_of.is_empty() || body.color_of.len() == body.mesh.triangles().len());
                assert!(body.mesh.vertices().iter().all(|p| p.is_finite()));
            }
        }
        count += 1;
        if begin.elapsed() > slowest {
            slowest = begin.elapsed();
            if let (Some(copy), true) = (&copy, slowest.as_secs() > 1) {
                std::fs::copy(copy, Path::new(copy).with_extension(format!("slow{}", slowest.as_millis())))
                    .unwrap();
            }
        }
        assert!(begin.elapsed().as_secs() < 30, "file {count} of seed {seed} takes too long");
    }
    println!("{count} files, {read} of them read, {slowest:.0?} at most");
}

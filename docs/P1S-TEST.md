# P1S live test

First test of `crates/device` with a real Bambu Lab P1S over the local network. Until now only mock printers on
loopback were used. Work from top to bottom: the steps go from reading to printing, and each relies on the ones before.

Do not write addresses, serial numbers, access codes, certificate fingerprints or camera pictures into this file.
Record `pass`, `fail` or `skipped`, and the wording of any error.

**[C]** marks behaviour that rests on community documentation only, not on Bambu Lab's or on Orca's source. If such a
step fails, suspect our assumption first:

| Assumption | Used in steps |
|---|---|
| A job names its file as `file:///sdcard/...` | 9 |
| Bit 29 of the reported `fun` value tells that Developer Mode is off (`commands_locked`) | 3, 6 |
| "success" does not prove a start; the printer becoming busy within 30 s does, a new error code disproves it | 9 |

## Before the start

- Firmware version: 01.06.30.01
- Date: 2026-12-24
- [ ] Memory card inserted, bed clear, AMS loaded.
- [ ] LAN Only Mode on, then Developer Mode on, then LAN live view on.
- [ ] Access code read again afterwards, since it may have changed.

## Read only

`crates/device/examples/bambu-read-only.rs` runs these four steps.

1. **Trust.** Run `test()` without a pinned certificate. It refuses and shows the certificate; compare the serial
   number with the printer's, then accept. Proves TLS and the trust step.
   - Result: pass. The certificate names the printer's serial number.
2. **Login.** Run `test()` again, then once with a wrong access code. Proves the MQTT login, the firmware readout and
   the error for a wrong code.
   - Result: pass. The wrong code gives "the printer refused the credentials: the access code is wrong".
3. **Status [C: `commands_locked`].** Watch for a few minutes and compare temperatures and AMS slots with the
   printer's screen. `commands_locked` is false. Proves that full and partial reports merge correctly.
   - Result: pass for 25 s: full and partial reports, AMS slots, `commands_locked` false. Not yet
     compared with the screen.
   - Nozzle: does `bambu-read-only.rs` show the size and material that are set at the printer?
   - Result:
4. **Camera.** Keep the picture open for a few minutes. Proves the JPEG stream on port 6000 and that it uses the same
   certificate.
   - Result: pass for 15 s, 10 pictures (0.7 per second), same certificate. A run of minutes is still to do.

## Harmless control

5. **Light.** Switch the chamber light on and off. Proves that the printer runs unsigned commands.
   - Result: pass (`crates/device/examples/bambu-light.rs`). Reported off after 4.0 s, on after 1.1 s, and seen by eye.
6. **Developer Mode off [C: `commands_locked`]** (optional). Switch it off and repeat step 5. The error names LAN Only
   Mode and Developer Mode. Switch it on again and check the access code.
   - Result:

## Upload only

The file for these steps comes from our slicer. For a small part in Bambu PLA Basic on the textured plate:

```
cargo build --release -p rslicer-cli
target/release/rslicer slice part.stl --package --output-dir out \
    --machine "Bambu Lab P1S 0.4 nozzle" --process "0.20mm Standard @BBL X1C" \
    --filament "Bambu PLA Basic @BBL P1S 0.4 nozzle" --set "curr_bed_type=Textured PEI Plate"
```

`out/plate_1.gcode.3mf` is the package. Slice again after every change to the slicer.

7. **Upload.** Send a small `.gcode.3mf` without printing it and find it on the printer's screen. Proves FTPS, session
   reuse on the data channel and an intact file.
   - Result: pass (`examples/bambu-upload.rs`). 50 KB in 1.6 s, the printer stayed idle.
8. **Cancel.** Cancel a large upload partway. Proves that the incomplete file is removed.
   - Result:

## Printing, with someone at the printer

9. **Print [C: file path, start confirmation].** Print a small part in one colour from an AMS slot other than the
   first. Proves the print command, the file path, the slot mapping and the start confirmation. If the job is accepted
   but nothing starts, note the message on the screen and how long it took.
   - Result: pass (`examples/bambu-print.rs`). PLA from the second AMS slot, 20 layers. Busy 4.1 s after the
     command, so path, mapping and start confirmation hold. 10 min 29 s against 8 min 35 s estimated. No faults, heaters
     off at the end. Until the job begins, percent and layers are still those of the previous one.
10. **Busy.** While it prints, send another job with print start: it is refused before the upload. Then send a file
    without print start: it arrives and the print goes on.
    - Result: pass (`examples/bambu-control.rs`). "the printer is busy: it is already printing"; the file alone arrives.
11. **Control.** Pause, resume, then stop. Proves job control and that the status follows.
    - Result: pause and resume pass. Paused within 5 s, when the printer lets the nozzle cool to 90 °C; printing again
      without a fault. A stop from the paused state is accepted and the heaters go off. Stopping while it
      prints: accepted once during the preparation; with layers on the plate still open.
    - During the pause, homing and moving an axis are refused, and unloading filament works.
    - Result: homing is refused by our table; not sent. Unloading not tried.
    - Does the status give the print a number of its own (`is_unique`), or only its name? A stop that expects another
      print is refused.
    - Result: only the name, so two prints of one file name cannot be told apart. A command for another print is refused.
12. **Several spools** (optional). Print a small part in two colours. Proves the mapping of more than one spool.
    - Result: partly. Slots 2 and 3 were chosen correctly, and the first change worked. At the change back the printer
      paused with 0700-8003 and 0700-2200-0002-0004, as spools too large for the AMS had jammed. The commands of the
      change are those of Orca. While it struggled, `tray_now` named slot 1 and then the external spool, neither of
      which was in use. Afterwards `tray_now` stayed at 254, the external spool, and
      the next print paused with 07FF-8003 and 07FF-2000-0002-0004: filament was still in the extruder. A full print with
      changes in both directions is open.

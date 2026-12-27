# Tests on real printers

The tests of `crates/device` use simulated printers, which only do what we believe a real one does. So each protocol also
needs a run on real hardware. This document has the steps and the results so far.

## What has been tested

| Printer | Firmware | Date | State |
| --- | --- | --- | --- |
| Bambu Lab P1S with AMS | 01.06.30.01 | 2026-12-24 | reading, light, upload, printing, pause and resume pass; gaps are listed [below](#open-questions) |

No other printer has been tried. If you have one, run the steps and
[tell us](https://github.com/AndrewLemons/rslicer/issues/new?template=bug_report.yml), also when everything works.

**Never publish addresses, serial numbers, access codes, certificate fingerprints or camera pictures.**

## Steps for a Bambu Lab printer

Go from top to bottom: the steps lead from reading to printing, and each relies on the ones before. The examples are in
`crates/device/examples` and take the connection from `BAMBU_HOST`, `BAMBU_SERIAL` and `BAMBU_CODE`.

Before the start: insert a memory card, clear the bed, load the AMS. Turn on *LAN Only Mode*, then *Developer Mode*, then
*LAN live view*, and read the access code again, since it may have changed.

| | Step | Example | It passes if |
| --- | --- | --- | --- |
| 1 | **Trust**: connect without a known certificate | `bambu-read-only` | the connection is refused, and the certificate names the serial number |
| 2 | **Login**: once with the right and once with a wrong code | `bambu-read-only` | the error says that the access code is wrong |
| 3 | **Status**: watch for some minutes | `bambu-read-only` | temperatures and slots agree with the screen, `commands_locked` is false |
| 4 | **Camera**: keep the picture open | `bambu-read-only` | pictures keep coming, over the same certificate |
| 5 | **Light**: switch it off and on | `bambu-light` | the light follows, and so does the status |
| 6 | **Developer Mode off** (optional): repeat step 5 | `bambu-light` | the error names LAN Only Mode and Developer Mode |
| 7 | **Upload** without printing | `bambu-upload` | the file is on the screen of the printer, which stays idle |
| 8 | **Cancel** a large upload partway | | the incomplete file is gone |

The rest moves the machine. **Somebody has to stand at the printer.**

| | Step | Example | It passes if |
| --- | --- | --- | --- |
| 9 | **Print** a small part from a slot other than the first | `bambu-print` | it starts within 30 s with the right filament, and the heaters are off at the end |
| 10 | **Busy**: send another job meanwhile, with and without starting it | `bambu-control` | the first is refused before the upload, the second only arrives |
| 11 | **Control**: pause, resume, stop | `bambu-control` | the status follows each order |
| 12 | **Several spools**: a small part in two colors | `bambu-control` | both changes take the right slot |

For the file to print:

```sh
rslicer slice part.stl --package --output-dir out \
    --printer bambu/p1s --process bambu/standard-0.20 --filament bambu/pla-basic --set bed.type=textured_pei
```

`out/plate_1.gcode.3mf` is the package.

## Behavior of the P1S

- A job names its file as `file:///sdcard/…`. *Success* does not prove a start. The printer turning busy does, about 4 s later.
- Until a job begins, percent and layers are still those of the previous one.
- The status gives a print no number, only its name, so two prints of one file cannot be told apart. That is why each print
  sent gets a number in its file name.
- While paused, the nozzle cools to 90 °C. Moving an axis and homing are refused.
- While the AMS struggles with a spool, `tray_now` names slots that are not in use. It can stay at 254, the external spool,
  and then the next print stops because filament is still in the extruder.
- The print took 10 min 29 s against an estimate of 8 min 35 s.

## Open questions

- Steps 6 and 8, and a camera that runs for minutes.
- Bit 29 of the reported `fun` value is taken to say that Developer Mode is off. That comes from the community's
  documentation, and only the case with it turned on was seen.
- Stopping a print that already has layers on the plate.
- A whole print with changes of filament in both directions. One change worked. The next jammed on spools too large for the AMS.

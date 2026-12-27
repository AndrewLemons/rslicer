# Security policy

rslicer opens files from the internet and controls printers. [docs/THREAT-MODEL.md](docs/THREAT-MODEL.md) says what a file, a
preset, a library or a printer may do, and how rslicer enforces it.

## Reporting a vulnerability

Please do not open a public issue. Use
[private vulnerability reporting](https://github.com/AndrewLemons/rslicer/security/advisories/new) on GitHub, which only the
maintainers can read.

Include the version, the system, what an attacker gains, and a file or steps that show the problem. We tell you what we find, agree on a date with you, and name you in the advisory if you like.

## What counts

- a project, model, drawing, preset, library or G-code file that runs a program, reads or writes other files, or makes network
  requests without the user's consent
- G-code or settings that can damage a printer or start a fire and get past the questions that rslicer asks
- passwords, access codes or addresses of printers that end up in files, logs or with the wrong server
- a file that takes all memory or never ends, beyond the limits in the threat model

A plain crash, or a bad print from ordinary settings, is a bug. Please open an issue for it.

## Supported versions

Only the latest release gets fixes.

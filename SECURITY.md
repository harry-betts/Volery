# Security

Volery's whole point is that the server can't read or forge anything, so security reports are very welcome.

## Reporting a problem

Please report vulnerabilities privately through GitHub: [Security → Report a vulnerability](https://github.com/harry-betts/Volery/security/advisories/new). Don't open a public issue for them.

Helpful to include: what an attacker can do, who the attacker is (the server, another account, a removed browser, someone on the network, an agent), and steps to reproduce.

## What's in scope

The threat model, what the server can and can't see, and the known limits are in [docs/security.md](docs/security.md). The cryptographic design is in [DESIGN.md](DESIGN.md) and [docs/decisions](docs/decisions).

## Supported versions

Fixes go into the latest release. There are no long-term support branches yet.

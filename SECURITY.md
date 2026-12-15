# Security policy

Volery is built so that your server can't read or forge anything. If you find a way around that, or any other security problem, we want to hear about it.

## Reporting a vulnerability

Report it privately on GitHub: [Report a vulnerability](https://github.com/harry-betts/Volery/security/advisories/new). Please don't open a public issue for it.

It helps to include:

- what an attacker can do;
- who the attacker is: the server, someone on the network, another account, a removed browser or machine, a member of your account, or an agent;
- steps to reproduce, and the version you tested.

## What counts

How Volery protects you, what the server can and can't see, and the known limits are explained in [docs/security.md](docs/security.md). A way to break any protection described there is a vulnerability. The limits listed there are known and don't need a report, unless you find they're worse than described.

The cryptographic design is in [DESIGN.md](DESIGN.md) and [docs/decisions](docs/decisions/).

## Supported versions

Fixes go into the latest release. There are no long-term support branches yet.

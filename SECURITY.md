# Security Policy

## Reporting a vulnerability

Please report suspected vulnerabilities privately through [GitHub Security Advisories](https://github.com/Hello-Pork-Belly/tuxup/security/advisories/new). Do not disclose an unpatched issue publicly. Include the affected release or commit, impact, and reproducible details; redact credentials, private keys, personal data, and host identifiers. The maintainers will acknowledge and coordinate a response through the advisory.

## Supported versions

Security fixes are provided for the latest stable release. Older releases are not maintained; upgrade to the latest release before reporting a newly discovered issue where possible.

## Security design

- The OS gate rejects unsupported distributions and releases before execution (fail-closed).
- The installer verifies downloaded release files against the published `SHA256SUMS` before installation. A checksum verifies integrity against that file; it is not a signature or independent proof of publisher identity.
- Rust crates forbid unsafe code with `#![forbid(unsafe_code)]`.
- The stdio MCP interface is read-only: tools report diagnostics, status, catalog data, or dry-run plans; they do not apply changes.
- VPS hardening checks for an authorized SSH public key before changing SSH configuration, validates the configuration, preserves the SSH port in firewall rules, verifies the service, and defines rollback actions.
- Transactions verify changes and compensate reversible steps on failure where rollback actions are available. Rollback can itself fail; inspect reported rollback errors and retain backups.

These safeguards reduce risk but do not guarantee that every operation or rollback succeeds on every host. Review previews and maintain independent backups before making system changes.

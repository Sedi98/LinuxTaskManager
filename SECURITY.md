# Security

Please don't report vulnerabilities in public issues. Use
[private vulnerability reporting](https://github.com/Sedi98/LinuxTaskManager/security/advisories/new).

Of most interest: the root helper (`src/admin.rs`), and everything run through `pkexec`, `systemctl` or `loginctl`.

Only the latest `main` gets fixes.

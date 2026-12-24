# Security Policy

## Supported versions

Mind Place is pre-1.0. Security fixes are applied to the latest release line.

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting for this repository when available. Do not include private conversation data, archive contents, tokens, credentials, or other personal information in a public issue.

For ordinary bugs that do not expose sensitive information, open a regular GitHub issue with the smallest reproducible example possible.

## Security model

Mind Place stores archives locally, renders saved content through a restricted desktop Content Security Policy, sanitizes rendered Markdown/HTML, and uses a browser extension with minimal permissions. Automatic capture is off by default and turned on separately for ChatGPT, Claude and Gemini. Each one asks only for access to its own site, reads only the messages that are already loaded, and does not scroll or load additional history.

A new archive is encrypted on disk. Its key is wrapped under the owner password (Argon2id, AES-256-GCM) and then under the Windows account (DPAPI), so neither a program running as the same Windows user nor the password alone can obtain it from the files. The offline recovery code opens the archive on another computer and sets a new password. An encrypted archive made by an earlier version is re-wrapped at its next unlock; a copy of its old key file, made before that, can still open it, so only an archive created with this version has the full guarantee. An unencrypted archive made by an older version stays unencrypted. Mind Place locks when the PC sleeps, when Windows locks (a setting, on by default) and after 30 minutes without use.

What this does not stop: malware that runs while the archive is unlocked, or that records the password as it is typed.

AI tools can read the archive only after the owner approves each one. Tools on this computer use a local connection. Web tools use an optional remote connection that is off by default and closes when the app locks. Web tools added that way read every saved chat except the ones the owner keeps private, once the owner confirms sharing for that tool. Obvious secrets are masked before an answer leaves the computer that way. Masking recognizes common shapes only; it is not a guarantee. A hosted ChatGPT connection, which the packaged app does not include, is separate: it reads only the chats the owner chose for it, without masking.

A link in a saved chat opens in the default browser, and only for `http` and `https`. The local log `mind-place.log` holds times and error codes, never chat text, titles, passwords or keys.

Mind Place does not protect against malware that runs while the archive is unlocked.

# Security Policy

## Supported versions

Mind Place is pre-1.0. Security fixes are applied to the latest release line.

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting for this repository when available. Do not include private conversation data, archive contents, tokens, credentials, or other personal information in a public issue.

For ordinary bugs that do not expose sensitive information, open a regular GitHub issue with the smallest reproducible example possible.

## Security model

Mind Place stores archives locally, renders saved content through a restricted desktop Content Security Policy, sanitizes rendered Markdown/HTML, and uses a browser extension with minimal permissions. Automatic capture is off by default and turned on separately for ChatGPT, Claude and Gemini. Each one asks only for access to its own site, reads only the messages that are already loaded, and does not scroll or load additional history.

A new archive is encrypted on disk. Its key is protected by the Windows account (DPAPI), and the password locks the app. The password does not yet protect the key itself: a program that runs as the same Windows user can obtain it (`MP-SEC-13`). The recovery code opens the archive on another computer together with the password; it does not reset a password. An archive made by an older version stays unencrypted.

AI tools can read the archive only after the owner approves each one. Tools on this computer use a local connection. Web tools use an optional remote connection that is off by default and closes when the app locks. Web tools read every saved chat except the ones the owner keeps private, once the owner confirms sharing for that tool. Obvious secrets are masked before an answer leaves the computer. Masking recognizes common shapes only; it is not a guarantee.

A link in a saved chat opens in the default browser, and only for `http` and `https`. The local log `mind-place.log` holds times and error codes, never chat text, titles, passwords or keys.

Mind Place does not protect against malware that runs while the archive is unlocked.

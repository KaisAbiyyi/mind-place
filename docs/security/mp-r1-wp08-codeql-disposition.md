# MP-R1-WP08: CodeQL `rust/weak-sensitive-data-hashing` disposition record

Stack: `MP-R1-WP08` step 2 (PRs #246 to #250 and the review-fix PR stacked on #250). Lock: `remote-gateway`.
Independent review: [#246 comment 7432933704](https://github.com/KaisAbiyyi/mind-place/pull/246#issuecomment-7432933704) (head `58524ad5b6c2a5580e73fed97137363081c16cbc`) and the stack summary [#250 comment 7432934282](https://github.com/KaisAbiyyi/mind-place/pull/250#issuecomment-7432934282).

This file **records** the reviewer's recommendation and the implementer's triage. It is **not** owner approval, accepted risk or a waiver. It changes no CI policy: `scripts/supply-chain/sarif.mjs` keeps "all security-extended findings block; no automatic suppression". No query was suppressed, no path excluded and no variable renamed to hide a result. The `CodeQL rust` check stays red until the owner decides how to treat this disposition.

## Findings

| Location | What is hashed | Source of the value |
| --- | --- | --- |
| `crates/integration-core/src/oauth/mod.rs` (`sha256_hex`) | Authorization codes, access tokens and refresh tokens, used as in-memory map keys for the current unlock epoch. | Prefix + 32 bytes from `getrandom` (256 bits). |
| `crates/integration-core/src/clients.rs` (`credential_hash`) | Local `mpc_v1_` credentials. The line is unchanged from the base; CodeQL now reaches it through a new data flow. | Prefix + 256 random bits. |

No human-chosen password, PIN or passphrase is hashed with plain SHA-256 anywhere in this stack. Cloud client secrets (`mpg_cs_v1_` + 256 random bits) use domain-separated SHA-256 in `oauth/registry.rs` under the same reasoning (not flagged).

## Reviewer recommendation

**ACCEPT as a false positive** for "password needs a slow KDF". The values are uniformly random 256-bit tokens, not low-entropy passwords. Guessing one from its SHA-256 costs about 2^256 work. A password KDF (Argon2, bcrypt) on the `/mcp` bearer path would add a CPU cost per request (a denial-of-service lever) and put the T6 deadline at risk. If more defence in depth is wanted for the in-memory map keys, the reviewer suggests keyed HMAC-SHA-256 with a random per-session key.

## Implementer position

Agrees with the recommendation. The HMAC alternative is not implemented in this stack. It stays an owner option and would be a separate, bounded change.

## Status

| Item | Status |
| --- | --- |
| Independent reviewer recommendation | Recorded (ACCEPT as false positive) |
| Owner decision | **Pending** |
| CI policy change | None |
| `CodeQL rust` check | Red, by policy, until the owner decides |

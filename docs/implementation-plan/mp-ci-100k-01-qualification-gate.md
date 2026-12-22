## 2026-12-22 MP-CI-100K-02: parallel native run, explicit inputs, faster indexing

This section wins where older text below disagrees. What the 100K proves is unchanged: 100,000 real files, 1,000,000 search entries, one database, 10,000 files per root, unchanged raw bytes and the full integrity checks.

**Order.** The 100K starts right after the 100-file smoke test. It does not wait for the native Windows run, because it uses nothing from it. `preflight` now checks identity only (frozen PR, base, head, merge commit and native contract). `prerequisite-coordination` waits for the native run next to the 100K. The `provenance` and `qualification-accepted` jobs need its success, and `attest` and `accept` also read the native results from GitHub again themselves. A failed, skipped, cancelled or missing native run therefore never leads to provenance or acceptance, even when the 100K passed first.

**Only the native run failed.** Rerun *all* jobs of the native run on the same head, wait until it passes, then choose "Re-run failed jobs" on the MP-10C run. The 100K job is not repeated: provenance downloads the raw receipt of the original scale attempt. Any new commit needs a new decision by the gate as usual.

**Dependabot.** Dependabot PRs behave like Drafts: cheap checks run and the 100K is PENDING. A Ready Dependabot PR still runs `100K qualification accepted`, and that job fails with a PENDING message. This is on purpose, because GitHub reports a *skipped* required check as success. Dependency updates reach `main` through one combined PR.

**Inputs, policy `mp10c-workload/v3`.** The fingerprint is now an explicit list instead of "everything except docs":

- the crates `archive-core`, `document-core`, `index-core`, `security-core` and `state-core` (whole folders);
- every `Cargo.toml`, `Cargo.lock`, `rust-toolchain(.toml)`, `.cargo/`;
- `extension/public-key.txt`, which `archive-core` compiles in;
- `.gitattributes`, which decides the line endings of compiled-in SQL files;
- the runner, environment and steps of the smoke and 100K jobs.

UI, npm, extension code, `src-tauri` code and other crates no longer start a new 100K. After compiling, the smoke job runs `mp10c_ci_gate.py compiler-inputs`. It reads the compiler's own dependency files and fails when a repository file is not on the list, is not tracked by Git, or when the report looks incomplete. It also refuses a build script in one of our crates, because such a script can read files that the compiler does not report. The same limit applies to a third-party macro that reads a repository file without telling the compiler; none is used today. Proofs of v1 and v2 are never reused, and reuse stays inside the same PR.

**Step times.** The scale receipt has two new fields, `initial_index_step_ms` and `reconciliation_step_ms`. All older fields and assertions stay.

**Indexing.** One folder refresh uses one write connection and checks each object storage folder once. Every file still has its own transaction and commit with both permission checks inside, the unlock lease is checked before every transaction, any error drops the connection, and the object's full path is checked for links before it is published.

**Encrypted report.** `Encrypted documents / 10000 files (REPORT ONLY, NOT 100K)` measures encrypted storage, which the app uses for new archives. Nothing depends on it and it can never replace the 100K.

**Not measured yet:** no 100K has run with these changes.

## 2026-10-30 native execution identity and contract binding

The independent native contract is mp-native-contract/v2, SHA-256 over canonical JSON with sorted input paths, file modes and per-file SHA-256 digests. It is separate from WORKLOAD_POLICY = mp10c-workload/v2; changing native CI, native tests, or native verifier inputs does not by itself requalify the 100K indexing workload.

Included inputs: the complete .github/workflows/ci.yml and, only for a candidate explicitly classified as an MP-9B vault candidate, .github/workflows/mp9b-sqlcipher-qualification.yml; Cargo.toml, Cargo.lock, package.json, package-lock.json, src-tauri/Cargo.toml, src-tauri/tauri.conf.json; optional .cargo/config.toml, .npmrc, .nvmrc, Rust toolchain files, root build/config files; and every tracked file under .github/actions/, crates/, src/, src-tauri/, test/, scripts/, extension/, .cargo/ and public/. This covers runner/OS and action references, toolchain setup, commands/flags, native build scripts, dependency locks, security/storage/native test definitions and referenced scripts.

Exclusions: documentation, .github/workflows/mp-10c-scale.yml and unrelated workflow files are not native execution inputs. The MP-10C workload policy independently excludes CI scheduling, verifier/coordinator scripts and documentation. There is no YAML-name-only interpretation: the complete relevant workflow files are hashed as content, and missing required inputs fail closed.

Candidate requirements are explicit: PR #127 is mp9b-vault and requires the SQLCipher workflow; PR #129 is mp-ci-100k-infrastructure and does not. Other ordinary PRs use the explicit non-vault default. File existence never decides whether SQLCipher is mandatory. A missing SQLCipher workflow for a vault candidate is a hard failure.

Every native CI pull_request run and every explicitly PR-bound workflow_dispatch run uploads native-contract.json in the same workflow run/attempt. It records repository, PR, head repository/branch/SHA, base repository/branch/SHA, merge checkout SHA, contract policy/fingerprint, candidate requirement and run ID/attempt. For pull_request runs, the coordinator requires the exact GitHub PR association; for workflow_dispatch, it requires explicit PR/head/base inputs, the selected PR head branch, a live same-repository PR match and same-run/attempt evidence. Unbound dispatch runs are never accepted. Both CI and MP-10C dispatches are separately bound to the exact current PR merge ref.

The coordinator rechecks the live PR before and after evidence inspection. A changed head, base repository, base branch or base SHA invalidates the frozen candidate. It runs on Ubuntu; the expensive Windows indexing job cannot start until exact native evidence passes. Draft CI may upload provenance, but a skipped Windows Product job cannot satisfy the prerequisite.

mp10c-workload/v2 and the prior 100K receipt policy are unchanged. Native-only files and workflows remain excluded from the workload fingerprint. The scale signature continues to bind the actual Windows runner, commands, flags, indexing steps and receipt assertions, while explicitly normalizing only the new PR/base repository identity and native-contract environment keys from the document-scale job. This keeps evidence-binding metadata changes from forcing a 100K reindex. Regression coverage asserts that adding those identity keys leaves the workload fingerprint unchanged. No new full-scale indexing or manual/final qualification is part of this correction.

## 2026-10-29 cloud recovery: versioned workload identity and Ubuntu gate

CI now separates the **v2 workload identity** (Rust source, dependencies, security/authority, native Windows smoke/100K execution contract) from **evidence verifier policy** (Python receipt parser, GitHub job/step verification and coordinator). The v2 fingerprint hashes Git tree mode/blob tuples plus a SHA256 of the Windows smoke/scale job runner-through-steps content. Scheduling/dependency edits above `runs-on`, verifier-only edits and docs no longer invalidate a successful identical workload. Any changed Windows step, receipt assertion, toolchain command, runner or production/test/security file still requires new scale work.

Legacy v1 proof may be reused **only after** independent verification of its exact old GitHub tree and original v1 fingerprint, full scale attempt job/steps, attestation attempt, raw ZIP+proof ZIP digests, byte equality, event/PR/source SHA, tier dimensions and recomputation of the **new v2 workload signature** from the original source's actual Git blob. A stricter current verifier can refuse that evidence. No old proof is silently relabeled as a new PASS. Manual/final/release still explicitly demand fresh work.

The new Ubuntu `prerequisite-coordination` job waits up to 80 minutes (85-minute runner cap) for source-exact native Product and applicable dual-platform SQLCipher jobs and their required successful steps. Queued/running/missing checks are pending rather than an early false red; verified failure/cancellation/skipped critical jobs are terminal failures; API errors remain untrusted, eventually fail closed. The Windows full job does not acquire a costly runner before coordinator success. It also rejects PRs superseded before indexing. GitHub job-level concurrency and second proof check continue to suppress redundant indexing on a queued follower. Draft remains development-only.

A parallel Rust fast-feedback job checks pinned Rust 1.90 rustfmt, workspace core compile, SQLCipher and vault MCP feature compilation, and focused security tests. Windows Product depends on that Rust job; Draft does not run Windows Product. No local owner data or machine is involved.

P2 Storage: cumulative PR-wide path filters still cause possible redundant Windows three-tier matrix after Ready. A trusted same-PR, same-workload storage receipt/cache has **not** been implemented yet; leaving this residual explicit avoids an unsafe skip and scope expansion. Keep full 10K/100K/1M and SQLite/FTS qualification for ready/release/final.

# MP-CI-100K-01 — Source-bound MP-10C qualification gate

Issue: [#128](https://github.com/KaisAbiyyi/mind-place/issues/128) · [Notion task](https://app.notion.com/p/406c4a6aaf7381c89564ef41a5c71336). This is CI-only work. It does not modify MP-9B or reopen the accepted MP-10C workload.

## CI policy and qualification scheduling

Every PR receives fast repository, TypeScript, reader/browser, build and qualification-policy feedback. The full Windows Product build and 10K/100K/1M storage qualification are deferred while a PR is Draft; they run when the PR becomes Ready for Review, on subsequent ready-PR pushes and on explicit dispatch where supported. The MP-10C workflow still makes its own fail-closed, PR-bound evidence decision and retains its 100-file smoke and final acceptance contracts. A Draft without matching 100K evidence reports **qualification PENDING / NOT RUN**; a green development check or skipped native job is not acceptance. The separate **100K qualification accepted** job runs on `ready_for_review`, subsequent ready-PR pushes, manual/final dispatch and release tags. It fails without authenticated fresh or matching prior full evidence. Configure the final qualification and Windows native checks as required merge checks; development success alone does not grant acceptance. Both takeover PRs remain Draft until independent approval.

**Fingerprint and acceptance boundary:** The MP-10C `excluded()` contract deliberately excludes `.github/workflows/ci.yml` and unrelated workflows from the 100K document-scale input fingerprint; the Rust source, lockfile, security contracts, benchmark, scale workflow, and **this gate script/tests** remain included. At integrated PR #127 HEAD `6dde133`, the gate verified identical fingerprint `4b8a201f23026b25d2bc4b6cd2fb908ef753d249b20fd2a93e5f61625fe871ee` and reused prior accepted full run `40683383688` without indexing again. This reuse is valid for that version's effective inputs, not a new PASS. The subsequent correction to the gate script explicitly **changes the fingerprint**: the original 100K proof remains preserved but cannot qualify a later head containing this security fix. Only after the final candidate is frozen and real native prerequisites pass may an authorized final 100K run produce new evidence; never launch it just for Draft feedback.

**Native prerequisite safety:** The green fast-feedback workflow on Draft can contain a `Verify Windows product` job with `conclusion=skipped`. The 100K `preflight` now independently fetches the exact Windows Product and applicable Windows/Ubuntu SQLCipher job results, and verifies the critical steps actually completed successfully. It rejects a workflow-level SUCCESS whose native test jobs were skipped. Never interpret GitHub's treatment of skipped required jobs as native acceptance. Final review/merge still requires actual native Windows/SQLCipher gates and owner approval; do not weaken branch protection to make draft-only status green.

Full indexing waits for the smoke plus successful **same-source** Windows Product CI and, when present, Windows/Ubuntu SQLCipher CI. The full job rechecks proof after acquiring its concurrency slot. Manual/final dispatch requires a positive `pr_number` and selection of that open, same-repository PR's current head branch; default-branch, stale-head, fork, closed-PR and PR-zero dispatches fail before indexing. All jobs checkout the gate's frozen commit. Dispatch tests the exact PR head; ordinary PR runs test the synthetic merge. Reuse remains same-PR and requires identical effective inputs, so an unrelated push can reuse either event's verified evidence without treating branch and merge SHAs as interchangeable.

The source/dependency fingerprint includes the tracked object IDs, file modes and paths of production Rust code, tests, lockfile/toolchain, security, authority, and the scale workflow itself; non-input documentation/templates and unrelated workflows are deliberately excluded. This avoids GitHub's cumulative PR paths filter. No reuse is possible until matching *successful* full scale provenance exists.

### Split evidence and safe retry

1. Full Windows job runs the unchanged **100,000 files / 1,000,000 FTS chunks** test; validates the exact-tier raw receipt and **immediately uploads** `mp10c-raw-100000-attempt-N` (90-day retention).
2. The lightweight `Source-bound 100K provenance (no indexing)` job downloads that original scale-attempt artifact and checks the frozen checkout fingerprint, PR identity, branch SHA and event provenance. A PR merge's second parent is read with `git cat-file -p HEAD`, including in shallow checkouts. Its `mp10c-qualified-100000-attempt-M` artifact contains the exact raw receipt plus version-2 provenance recording both the original scale attempt N and attestation attempt M.
3. If provenance alone fails, **rerun failed provenance/acceptance jobs only**, never the successful indexing job. The raw artifact remains inspectable and attempt-specific names prevent accidental overwrite. Future reuse verifies the original full job through `/attempts/N/jobs` and attestation through `/attempts/M/jobs`, both required step sets, run/SHA/PR/event binding, both unexpired artifacts and their independent GitHub SHA256 ZIP digests, exact raw 100K assertions and byte equality. It independently fetches the qualified Git commit/tree from GitHub, validates merge parents or dispatch PR history, and recomputes the effective-input fingerprint from that tree instead of trusting a fingerprint merely printed inside a proof.
4. If raw evidence, job status, attestation or provenance is missing, stale, expired, tampered, or mismatched, **fail closed**. A green lightweight gate, skipped heavyweight job, or prior failed workflow is never new 100K PASS. Old incompatible artifact schemas are not accepted.

### Recovery of 2026-10-27 original failed run

[Run #40499159529](https://github.com/KaisAbiyyi/mind-place/actions/runs/40499159529), authored source `3c5d7c3c0d2c8645ed83e4c4d29f2f68dc56dfe2`, synthetic merge `2e40048f79df4cdb558866ff52b7d6afd1f798bf`: the GitHub Windows job log proves the 100K test and exact raw-tier validation finished successfully; the overall workflow failed on the old shallow checkout attestation. Only a **100-file smoke artifact** was uploaded, so there is **no authoritative raw 100K artifact to recover or reuse** under the revised contract. Printed log JSON may be audited as historical performance evidence but cannot substitute for an authenticated raw file, successful attestation and correct source fingerprint. Never invent a receipt or mark the run PASS.

### Current performance evidence

Historical run log: 100K fixture generated in about **68.2 seconds**; initial indexing 10 × 10K roots took **15,569.2 seconds**, and first-root reconciliation took **1,067.6 seconds**. Total exact test **16,959.1 seconds**. Indexing clearly dominates. Per-stage scanner/extraction/FTS write time is **not individually instrumented** yet; do not attribute the entire indexing time to FTS without profiling. Keep 10K-per-root cap, authorization/revocation, raw byte integrity and full 1M FTS chunks unchanged.

### Mandatory operator sequence: native CI first, MP-10C second

The native CI workflow and MP-10C qualification workflow are separate operations. **Dispatching MP-10C does not automatically dispatch CI**, and dispatching CI does not start MP-10C. Bounded coordination is a safety net, not a CI launcher.

1. Freeze the candidate branch and record the exact open same-repository PR number, head branch, head SHA and base SHA. Do not continue if any of these change.
2. Dispatch the CI workflow `.github/workflows/ci.yml` on that exact candidate head branch. Supply all three required inputs: `pr_number`, `head_sha` and `base_sha`. The workflow independently resolves the live PR, rejects a closed/forked/stale candidate, and checks out that PR's synthetic merge ref. Never dispatch CI from the default branch or from a different branch.
3. Acceptance needs the complete CI workflow to finish successfully. Verify successful Fast developer feedback, Fast Rust compile and vault feedback, **Verify Windows product**, and the same-run/attempt native execution evidence artifact. A green workflow summary alone is insufficient.
4. Verify the actual `jobs[].labels` against the authoritative workflow-derived `runs-on` requirements and verify every required critical step conclusion. A skipped, failed, cancelled, missing or duplicate Windows Product job is NOT native PASS. For a candidate whose explicit policy requires SQLCipher (currently PR #127), also require both `SQLCipher / ubuntu-24.04` and `SQLCipher / windows-2022` jobs and their critical steps on the exact candidate.
5. The two runs may overlap (MP-CI-100K-02), but dispatch CI first so a broken candidate shows early. Then dispatch `.github/workflows/mp-10c-scale.yml` from the same exact candidate branch. Supply the correct `pr_number`, frozen `head_sha`, frozen `base_sha`, and explicitly select `qualification=manual` or `qualification=final`. The selected branch and all supplied identity fields must still match the live PR.
6. Verify that MP-10C's coordinator reports exact-source native PASS and that final qualification remains bound to the same PR number, head repository/branch/SHA, base repository/branch/SHA, native contract policy and native contract fingerprint. A changed candidate requires restarting the sequence.
7. Keep the bounded 80-minute coordinator wait as a fail-closed safety mechanism only. It does not start CI, and it must never be treated as a substitute for step 2.

A normal Ready-for-Review PR event also starts native CI automatically. Draft PRs continue to defer Windows Product and final qualification. Draft development feedback and the 100-file smoke are not acceptance.

**Cached-proof behavior:** on an ordinary Ready PR, an authenticated same-PR 100K proof with identical workload fingerprint v2 may keep `run-heavy=false` and skip Windows 100K indexing. The native coordinator still runs and must PASS before the cached proof can be accepted. Explicit `manual`/`final` modes intentionally require fresh 100K qualification; do not dispatch either mode unless that expensive run is separately authorized.

If provenance attestation alone fails after a successful raw upload, inspect the raw artifact, then rerun the provenance job alone. Validate the final **whole workflow** outcome and qualified artifact before claiming acceptance.

Cheap regression command: `python3 -m unittest discover -s scripts/tests -p 'test_mp10c_*.py' -v`. Real depth-one clone coverage is mandatory.

### Existing acceptance held constant

100K synthetic physical documents, 1M FTS chunks, 10K per approved root, raw source preservation, SQLite/FTS integrity, Windows product/SQLCipher/security/revocation behavior and all unrelated acceptance gates remain mandatory. MP-10C prior Done/PASS evidence is historical and not a PASS on arbitrary new source. MP-9B remains independently owned by the `crypto-migration` lock. No automatic merge before independent review.

## Integration ownership for PR #127 and #129

The workflow, gate script, gate regression suite and this document are owned by **#129** (`ci-document-scale-workflow`). Integrate #129's validated commits into #127 by a normal merge and set #127's review base to #129's branch while stacked. This removes duplicate CI ownership from the security diff, preserves published history, and makes the final combined #127 head the expensive qualification target. Independent review may use that run to validate the infrastructure's integrated behavior; it must not claim that standalone #129, with different product inputs, earned a separate fresh 100K PASS. After independent approval, the integration order is #129 then #127; this handoff authorizes no merge. Moving the base later requires recomputing the fingerprint and preserving the same-PR proof checks.

The full Windows test has its own PR-bound concurrency group; lightweight gate and smoke jobs are not serialized behind 100K. Gate failure, expired or missing artifacts, failed/cancelled/skipped full steps, a changed source tree, wrong run attempt or event mismatch all deny acceptance. Logs from the original failed run remain historical evidence only; there is still no preserved authenticated 100K artifact to recover from that run.

## Local-first takeover verification (2026-10-28)

Single Codex local Windows execution owner, `codex-local-20261028-01a18146`, authorized in issues #126/#128. Before changes, 20 tests passed; new regression tests reproduced rejected manual proof and accepted PR-zero identity. The repaired suite has **28 passing tests**, including real shallow clones, a real attestation CLI process, exact event/head/branch binding, original-scale-attempt retry, independent GitHub-tree fingerprint verification, digest/tamper/failure denial and prerequisite CI identity. Actionlint 1.7.12 validates the workflow. Synthetic receipts used by unit tests are local fixtures, never uploaded qualification evidence. Hosted exact-head CI and a fresh frozen integrated 100K run remain pending; no new scale acceptance is claimed.

Live GitHub artifact inventory for historical run #40499159529 was rechecked on this date: only artifact `12731159218` (`mp10c-document-100`) exists, with ZIP digest `sha256:44728084c0de2f3157fbecaeb9323cdc626b423de3cbad6d5c2f9c215e49b8f2`. There is no retained raw 100K artifact. New workflow/script source also changes the effective fingerprint, so historical log output cannot qualify the new candidate.

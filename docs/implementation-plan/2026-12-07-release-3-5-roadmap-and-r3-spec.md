# Roadmap (Release 1–5) & Master SPEC: Release 3 (`v2.0.0`) — Mind Place × MPW Integration

* **Status:** PROPOSED (Planner: Neon) — Non-Blocking RFC (menunggu review & merge; status berubah menjadi `ADOPTED` saat merge)
* **Date:** 2026-12-07
* **Canonical References:** [`docs/MAIN-PLAN.md`](../MAIN-PLAN.md), [`docs/implementation-plan/2026-11-27-release-1-2-work-packages.md`](2026-11-27-release-1-2-work-packages.md)
* **Versi Target Release 3:** `v2.0.0` (Major bump — transisi dari *read-only archive* menjadi *active agentic context engine*)
* **Scope Repo:** `KaisAbiyyi/mind-place` (Core Archive & MCP Server) + `KaisAbiyyi/mind-place-workstation` / `MPW` (Orchestrator, CLI Runners, Context Compiler, Ledger)
* **Stack Utama:** Rust, Tauri 2, SQLite + SQLCipher, TypeScript, MCP (stdio / local IPC)

---

## Ringkasan Release & Proyeksi Versioning (SemVer)

| Release | Versi | Status | Fokus Utama |
| :--- | :--- | :--- | :--- |
| **Release 1** | `v1.0.0` | **IN_PROGRESS / INTEGRATION** *(menunggu freeze `MP-R1-WP10`)* | Import trio (`MP-R1-WP01`), Local read Claude Code & Antigravity (`WP02`), Topic/Curated store & gate (`WP03`–`WP06`), Constellation & UI2 (`WP07` + `MP-UI2-*`), Remote OAuth 2.1 gateway (`WP08`), dan Remote read Claude/Gemini (`WP09`). |
| **Release 2** | `v1.1.0` | **PLANNED** *(`MP-R2-WP01..05`)* | Remote curated write Claude/Gemini (`MP-R2-WP01`–`WP02`) + Workspace board, atomic claims, fencing token & agent hand-off (`MP-R2-WP03`–`WP05`). |
| **Release 3** | `v2.0.0` | **PLANNED** | Integrasi MP ↔ MPW, Light MCP Surface, Cache-Aware Compiler, Handoff Packet, Quality+Cost Ledger. |
| **Release 4** | `v2.1.0` | **PLANNED** | Rule/Lesson-first temporal superseding, Provider-Agnostic Skills, Hybrid+Recency Retrieval, Background Curation. |
| **Release 5** | `v2.2.0` | **PLANNED** | Evaluation harness, cross-provider coding suite, & head-to-head proof vs. Hermes + rival indie (`ai-memory`, `MemPalace`, `XERJ`, `Orka`). |

---

## Detailed Plan & Spec Index — Release 3 (`v2.0.0`)

```text
R3-WP01 (Bridge + Light MCP + Auto-Ingest)
   ├──► R3-WP02 (Cache-Aware Context Compiler)
   │       └──► R3-WP03 (Handoff Packet + Fencing Token)
   └──► R3-WP04 (Token, Latency & Quality/Cost Ledger) ──► consumes WP02 & WP03 telemetry
```

| WP | Dokumen Detailed Plan & Spec | Target Repo Utama | Kanonis (`MAIN-PLAN` / R2) | Target KPI / Acceptance Kunci |
| :--- | :--- | :--- | :--- | :--- |
| **R3-WP01** | [`2026-12-07-r3-wp01-bridge-light-mcp-ingest.md`](2026-12-07-r3-wp01-bridge-light-mcp-ingest.md) | `mind-place` + `MPW` | `MP-11F`, `MP-11L` | Light MCP schema `< 10 KB`; crash-safe idempotent ingest; runner overhead `< 15 ms` |
| **R3-WP02** | [`2026-12-07-r3-wp02-cache-aware-context-compiler.md`](2026-12-07-r3-wp02-cache-aware-context-compiler.md) | `MPW` + `mind-place` | `MP-11O`, `MP-11A` | 100% byte-deterministic `static_prefix`; prompt cache hit rate `>= 85%`; p95 compile `< 250 ms` @ 100k docs |
| **R3-WP03** | [`2026-12-07-r3-wp03-handoff-packet-fencing.md`](2026-12-07-r3-wp03-handoff-packet-fencing.md) | `MPW` + `mind-place` | `MP-R2-WP04` / `MP-WS-02`, `MP-WS-03` | Zero stale writes (`ERR_STALE_FENCING_TOKEN`); lossless Claude → Codex handoff tanpa user repeat |
| **R3-WP04** | [`2026-12-07-r3-wp04-token-latency-quality-ledger.md`](2026-12-07-r3-wp04-token-latency-quality-ledger.md) | `MPW` | `MP-NEW-B` *(via `MP-GW-01` retention)* | 0% token reconciliation drift; full overhead accounting; scorecard query `< 100 ms`; exportable JSONL |

### Pemetaan Kanonis ke `docs/MAIN-PLAN.md` §4 & R2 (*Absorbs / Extends*)

Untuk mencegah kontrak ganda dengan task ID kanonis di [`docs/MAIN-PLAN.md`](../MAIN-PLAN.md) dan [`2026-11-27-release-1-2-work-packages.md`](2026-11-27-release-1-2-work-packages.md):

| R3 WP | Relasi Kanonis | Penjelasan Keterkaitan |
| :--- | :--- | :--- |
| **R3-WP01** | **Absorbs / Extends** `MP-11F` & `MP-11L` | Mengimplementasikan transport agen lokal (`MP-11F`: stdio shim & Named Pipe/UDS dengan peer check) dan session auto-continuity hooks (`MP-11L`: auto-ingest transkrip sebelum compaction/akhir sesi + injeksi `--profile=light`). |
| **R3-WP02** | **Absorbs / Extends** `MP-11O` & `MP-11A` | Mengimplementasikan serialisasi context pack yang deterministik byte-per-byte (`MP-11O`) dan mengintegrasikan `Resume Pack` (`MP-11A`) ke dalam `CompiledContextPack` 2-layer di MPW. |
| **R3-WP03** | **Extends** `MP-R2-WP04` / `MP-WS-02` & `MP-WS-03` | Memperluas kontrak Workspace R2 (atomic claims dengan lease + fencing token pada `MP-WS-02` dan action hand-off brief pada `MP-WS-03`) ke level `mpw-daemon` multi-provider dengan `HandoffPacket` terstruktur & immutable di Mind Place. |
| **R3-WP04** | **Extends** keputusan `MP-NEW-B` (`MAIN-PLAN.md` / `MP-GW-01`) | Menjalankan keputusan retensi metadata pemakaian (model, token, waktu) dari `MP-NEW-B` di sisi MPW (`ledger_runs` & `ledger_turns`) tanpa menambahkan UI dasbor pemakaian ke dalam aplikasi Mind Place. |

---

## Invarian Arsitektur `v2.0.0`

1. **Immutable First:** Setiap sesi CLI runner yang selesai atau terputus wajib masuk ke raw archive Mind Place tanpa diringkas terlebih dahulu.
2. **Cache-Prefix Stability:** Layer statis pada prompt (`static_prefix`) tidak boleh berubah byte-per-byte di tengah sesi kecuali terjadi perubahan milestone/spec eksplisit.
3. **Exact-Once Ownership:** Tidak boleh ada dua CLI runner menulis ke task atau worktree yang sama secara bersamaan (dijamin lewat `fencing_token` monoton naik).
4. **Full Token Accounting:** Setiap token—termasuk overhead MCP schema, handoff serialization, dan background ingestion—wajib tercatat di ledger tanpa biaya tersembunyi.
5. **Security Boundary Preserved:** Seluruh jalur baru `v2.0.0` berjalan eksklusif pada `Tier::Local` (local IPC / loopback). Cloud tier (`Tier::Cloud`) tidak berubah dan tetap read-only.

---

## Ringkasan Roadmap Lanjutan (Release 4 – Release 5)

### Release 4 (`v2.1.0`) — Long-Lasting Memory & Procedural Loop (4 WP)
* **R4-WP01 — Temporal Superseding & Rule/Lesson-First Hierarchy:** Versioning pada curated nodes agar fakta lama otomatis ditandai *superseded* (nol *silent eviction*), dengan entri bertipe `decision` / `rule` / `lesson` sebagai *first-class citizen* (pola *PMB*).
* **R4-WP02 — Provider-Agnostic Skills Layer:** Penyimpanan *reusable skills/playbooks* dengan progressive disclosure dan provenance di Mind Place untuk seluruh CLI runner (melampaui *Hermes* & *Beacon*).
* **R4-WP03 — Hybrid Retrieval, Recency Ranking & Scale Optimization:** Gabungan FTS5 + semantic/entity retrieval + recency decay weighting (pola *XERJ*) di Rust/SQLite dengan target p95 compile latency `< 300 ms` pada skala ratusan ribu hingga jutaan token.
* **R4-WP04 — Background Curation & Provenance Guard:** Pipeline kurasi otomatis saat idle dengan validasi wajib ke raw `source_id`/`message_id` dan dukungan rollback penuh.

### Release 5 (`v2.2.0`) — Evaluation Harness & Head-to-Head Proof (3 WP)
* **R5-WP01 — Standard Memory Benchmark Runner:** Harness otomatis untuk subset LongMemEval, LoCoMo, dan stress-test skala besar dengan fixed judge & multi-seed runs.
* **R5-WP02 — Cross-Provider Coding & Handoff Suite:** Suite task coding/debugging multi-sesi lintas Claude → Codex → Gemini (Pass@1, redundant tool-call ratio, `$/solved task`).
* **R5-WP03 — Head-to-Head Showdown & Regression Gate:** Komparasi identik melawan Stateless, Naive RAG, **Hermes Agent**, serta rival indie terpilih (**`ai-memory`**, **`MemPalace`**, **`XERJ`**, **`Orka`**) sekaligus regression gate otomatis tiap perubahan Context Compiler.

---

## Matriks Verifikasi End-to-End Release 3 (`v2.0.0`)

Release 3 dinyatakan siap rilis (`v2.0.0`) jika seluruh 4 WP lolos unit/integration test masing-masing **dan** lulus skenario *smoke test* terpadu berikut:

1. **Start Task:** User membuat task bugfix di MPW dan meng-assign ke **Claude Code** menggunakan `CompiledContextPack` (`--profile=light`).
2. **Cache Check:** Setelah 5 turn, `ledger_turns` mengonfirmasi `prefix_hash` konstan dan cache hit rate **minimal 85%**.
3. **Simulated Quota Cutoff:** MPW memicu simulasi rate-limit 5 jam pada turn ke-6 → auto-ingestion menyimpan 6 turn mentah ke Mind Place dan menerbitkan `HandoffPacket` (`fencing_token = 1`).
4. **Cross-Provider Resume:** MPW meng-assign task yang sama ke **Codex** (`fencing_token = 2`) dengan `static_prefix` yang sama + `HandoffPacket`.
5. **Completion & Audit:** Codex menyelesaikan bugfix dan meloloskan test suite tanpa user mengulang konteks; `ledger_runs` mencatat total biaya gabungan kedua provider, nol *stale write*, dan seluruh artefak sesi tertaut penuh di Mind Place.

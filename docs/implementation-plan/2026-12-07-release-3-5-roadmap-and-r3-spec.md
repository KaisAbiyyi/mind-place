# Roadmap (Release 1–5) & SPEC: Release 3 (`v2.0.0`) — Mind Place × MPW Integration

* **Status:** Draft / Non-Blocking RFC
* **Date:** 2026-12-07
* **Versi Target:** `v2.0.0` (Major bump — transisi dari *read-only archive* menjadi *active agentic context engine*)
* **Scope Repo:** `mind-place` (Core Archive & MCP Server) + `mind-place-workstation` / `MPW` (Orchestrator, CLI Runners, Context Compiler, Ledger)
* **Work Packages (Release 3):** `R3-WP01`, `R3-WP02`, `R3-WP03`, `R3-WP04`
* **Stack Utama:** Rust, Tauri 2, SQLite + SQLCipher, TypeScript, MCP (stdio / local IPC)

---

## Ringkasan Release & Proyeksi Versioning (SemVer)

| Release | Versi | Status | Fokus Utama |
| :--- | :--- | :--- | :--- |
| **Release 1** | `v1.0.0` | **DONE** | Core local-first archive, SQLCipher, local MCP, private scopes (`MP-9C`) & 100k-file scale (`MP-10C`). |
| **Release 2** | `v1.1.0` | **DONE** | Read-only OAuth 2.1 remote gateway (Tailscale Funnel, `WP08`) & migrasi UI2. |
| **Release 3** | `v2.0.0` | **PLANNED** | Integrasi MP ↔ MPW, Light MCP Surface, Cache-Aware Compiler, Handoff Packet, Quality+Cost Ledger. |
| **Release 4** | `v2.1.0` | **PLANNED** | Rule/Lesson-first temporal superseding, Provider-Agnostic Skills, Hybrid+Recency Retrieval, Background Curation. |
| **Release 5** | `v2.2.0` | **PLANNED** | Evaluation harness, cross-provider coding suite, & head-to-head proof vs. Hermes + rival indie (`ai-memory`, `MemPalace`, `XERJ`, `Orka`). |

---

## Ringkasan Roadmap Lanjutan (Release 4 – Release 5)

### Release 4 (`v2.1.0`) — Long-Lasting Memory & Procedural Loop (4 WP)
* **R4-WP01 — Temporal Superseding & Rule/Lesson-First Hierarchy:** Versioning pada curated nodes agar fakta lama otomatis ditandai *superseded* (nol *silent eviction*), dengan entri bertipe `decision` / `rule` / `lesson` sebagai *first-class citizen*.
* **R4-WP02 — Provider-Agnostic Skills Layer:** Penyimpanan *reusable skills/playbooks* dengan progressive disclosure dan provenance di Mind Place untuk seluruh CLI runner.
* **R4-WP03 — Hybrid Retrieval, Recency Ranking & Scale Optimization:** Gabungan FTS5 + semantic/entity retrieval + recency decay weighting di Rust/SQLite dengan target p95 compile latency < 300ms pada skala ratusan ribu–jutaan token.
* **R4-WP04 — Background Curation & Provenance Guard:** Pipeline kurasi otomatis saat idle dengan validasi wajib ke raw `source_id`/`message_id` dan dukungan rollback penuh.

### Release 5 (`v2.2.0`) — Evaluation Harness & Head-to-Head Proof (3 WP)
* **R5-WP01 — Standard Memory Benchmark Runner:** Harness otomatis untuk subset LongMemEval, LoCoMo, dan stress-test skala besar dengan fixed judge & multi-seed runs.
* **R5-WP02 — Cross-Provider Coding & Handoff Suite:** Suite task coding/debugging multi-sesi lintas Claude → Codex → Gemini (Pass@1, redundant tool-call ratio, $/solved task).
* **R5-WP03 — Head-to-Head Showdown & Regression Gate:** Komparasi identik melawan Stateless, Naive RAG, Hermes Agent, serta rival indie (`ai-memory`, `MemPalace`, `XERJ`, `Orka`) sekaligus regression gate otomatis.

---

# SPEC: Release 3 (`v2.0.0`) — Mind Place × MPW Integration

## 1. Arsitektur & Invarian Sistem

Integrasi memisahkan tanggung jawab secara tegas agar kontrak data tetap bersih dan tahan skala besar:

* **Mind Place (`mind-place`):** *Single Source of Truth* untuk seluruh raw archive (immutable), curated nodes, provenance pointers, dan Light MCP server.
* **MPW (`mind-place-workstation`):** *Execution & Control Plane* untuk task board, claim/lease coordination, wrapper CLI runners (Claude Code, Codex, Antigravity CLI), Context Compiler, dan Quality+Cost Ledger.

### Invarian Wajib `v2.0.0`
1. **Immutable First:** Setiap sesi CLI runner yang selesai atau terputus wajib masuk ke raw archive Mind Place tanpa diringkas terlebih dahulu.
2. **Cache-Prefix Stability:** Layer statis pada prompt tidak boleh berubah byte-per-byte di tengah sesi kecuali terjadi perubahan milestone/spec eksplisit.
3. **Exact-Once Ownership:** Tidak boleh ada dua CLI runner menulis ke task atau worktree yang sama secara bersamaan (dijamin lewat *fencing token*).
4. **Full Token Accounting:** Setiap token—termasuk overhead MCP schema, handoff serialization, dan background ingestion—wajib tercatat di ledger.

---

## 2. `R3-WP01` — MP ↔ MPW Bridge, Light MCP Surface & Auto-Ingestion

### Tujuan
Menghubungkan seluruh CLI runner di MPW ke Mind Place dengan overhead token MCP seminimal mungkin, sekaligus menangkap seluruh log sesi secara otomatis ke immutable archive.

### Spesifikasi Teknis
1. **Local IPC Bridge:** MPW berkomunikasi dengan daemon lokal Mind Place melalui Unix Domain Socket (Linux/macOS) atau Named Pipe (Windows 11) dengan auth token lokal per-session, menghindari overhead HTTP/TLS remote gateway untuk trafik lokal.
2. **Light MCP Profile (`--profile=light`):**
   * Ekspos **maksimal 4 tool inti** untuk CLI runner: `mp_context_build`, `mp_memory_search`, `mp_memory_fetch`, dan `mp_handoff_read`.
   * Total ukuran JSON Schema seluruh definisi tool wajib **di bawah 10 KB** (target mengalahkan *MemPalace* 10.6 KB) dengan deskripsi padat tanpa contoh panjang di dalam schema.
   * Profile lengkap (`--profile=full`) tetap tersedia untuk kebutuhan admin/UI2.
3. **Auto-Ingestion Pipeline:**
   * Wrapper CLI runner di MPW menangkap stream percakapan mentah (JSONL/event stream dari Claude Code, Codex, Antigravity) secara asinkron.
   * Saat sesi berhenti (normal, crash, atau kena rate-limit), MPW melakukan *atomic flush* ke Mind Place sebagai `archive_source` baru dengan metadata `task_id`, `provider`, `model`, dan `git_commit_sha`.
   * Idempoten menggunakan hash `(session_id, sequence_no)` agar retry tidak menghasilkan duplikat.

### Kontrak Data
```json
{
  "type": "SessionIngestBatch",
  "schema_version": "2.0",
  "session_id": "sess_01J...",
  "task_id": "R3-WP01",
  "provider": "claude-code | codex | antigravity",
  "model": "sonnet-5.5",
  "worktree_ref": "feat/r3-wp01@a1b2c3d",
  "captured_at": "2026-12-07T06:00:00Z",
  "messages": [
    {
      "sequence_no": 1,
      "role": "user | assistant | tool",
      "content": "raw verbatim payload",
      "token_usage": {
        "input": 1200,
        "cached_input": 900,
        "output": 340
      },
      "content_sha256": "..."
    }
  ]
}
```

### Acceptance Criteria (`R3-WP01`)
* Total byte size JSON schema `tools/list` pada `--profile=light` **kurang dari 10.240 bytes (10 KB)**.
* Semua 3 CLI runner (Claude Code, Codex, Antigravity) dapat memanggil `mp_context_build` dan `mp_memory_fetch` melalui konfigurasi MCP yang di-inject otomatis oleh MPW.
* Simulasi *kill process* (`SIGKILL` / terminate paksa) di tengah sesi tetap menyimpan seluruh turn sebelumnya ke SQLCipher Mind Place tanpa korupsi database dan tanpa duplikasi saat replay.
* Overhead latency auto-ingestion ke runner utama **kurang dari 15 ms** (non-blocking async queue).

---

## 3. `R3-WP02` — Cache-Aware Context Compiler

### Tujuan
Menyusun paket konteks deterministik 2-layer yang memaksimalkan *prompt cache hit rate* di semua provider sambil menjaga ukuran *dynamic window* tetap ketat secara budget token.

### Spesifikasi Teknis
1. **Layer 1 — `static_prefix` (Cache-Frozen):**
   * Berisi: (a) potongan `SPEC.md` relevan untuk task aktif, (b) daftar curated nodes bertipe `decision` / `invariant` untuk scope proyek, dan (c) repo map ringkas.
   * Di-serialize secara **deterministik** (urutan key, sorting node berdasarkan canonical key, tanpa timestamp dinamis di dalam blok).
   * Menghasilkan `prefix_hash` (SHA-256). Selama `prefix_hash` tidak berubah, MPW menjaga blok ini identik di posisi awal system/context prompt lintas turn.
2. **Layer 2 — `dynamic_window` (Token-Budgeted):**
   * Berisi: (a) delta handoff terbaru (jika ada), (b) excerpt hasil `context_build` dari Mind Place yang relevan dengan sub-task saat ini, dan (c) active git diff / error log terakhir.
   * Menggunakan alokasi budget keras per komponen (contoh default: 40% handoff/state, 40% provenance evidence, 20% active diff/errors) dengan *hard ceiling* yang bisa dikonfigurasi per profil model.
3. **Provenance Binding:** Setiap potongan di Layer 1 maupun Layer 2 membawa referensi `(source_id, snapshot_id, message_id)` dalam metadata terpisah agar dapat diaudit tanpa membebani prompt utama.

### Kontrak Data
```json
{
  "type": "CompiledContextPack",
  "schema_version": "2.0",
  "task_id": "R3-WP02",
  "prefix_hash": "sha256:9f86d08...",
  "token_budget": {
    "max_total_tokens": 12000,
    "static_prefix_tokens": 4200,
    "dynamic_window_tokens": 3150
  },
  "static_prefix": {
    "rendered_text": "...",
    "node_revisions": ["node_arch_01@rev3", "spec_r3@a1b2"]
  },
  "dynamic_window": {
    "rendered_text": "...",
    "excerpts": [
      {
        "source_id": "src_01",
        "snapshot_id": "snap_04",
        "message_id": "msg_88",
        "tokens": 410
      }
    ]
  },
  "compile_latency_ms": 84
}
```

### Acceptance Criteria (`R3-WP02`)
* Pemanggilan compiler dua kali dengan state repository dan revision node yang sama menghasilkan `prefix_hash` dan `rendered_text` **100% identik (byte-for-byte)**.
* Pada simulasi sesi coding multi-turn (minimal 10 turn berturut-turut), **prompt cache hit rate** pada `static_prefix` mencapai **minimal 85%**.
* Total `static_prefix_tokens + dynamic_window_tokens` tidak pernah melebihi `max_total_tokens` yang ditetapkan.
* Latency kompilasi pada archive berisi 100.000 dokumen (skala `MP-10C`) tercatat **p95 di bawah 250 ms**.

---

## 4. `R3-WP03` — Provider-Agnostic Handoff Packet

### Tujuan
Memungkinkan perpindahan eksekusi task antar provider (misal Claude Code kena limit 5 jam lalu dilanjutkan Codex atau Antigravity) secara *lossless* tanpa user mengulang konteks dan tanpa risiko *race condition*.

### Spesifikasi Teknis
1. **Exact-Once Claim & Fencing Token:**
   * Setiap kali runner mengambil task di MPW, MPW menerbitkan `lease_id` dengan TTL dan `fencing_token` (integer monoton naik).
   * Runner wajib mengirim heartbeat berkala; jika quota habis atau proses mati, lease otomatis *expired* atau di-release secara eksplisit (`status = HANDOFF_PENDING`).
   * Setiap commit/write state atau penyimpanan handoff wajib menyertakan `fencing_token` aktif; token kadaluarsa langsung ditolak.
2. **Structured Handoff Serialization:**
   * Sebelum melepaskan lease (atau via extractor lokal saat forced stop), MPW membangkitkan `HandoffPacket` terstruktur yang menyimpan state faktual, bukan ringkasan naratif bebas.
   * Paket disimpan immutable di Mind Place sehingga runner berikutnya cukup memuat `static_prefix` (yang sama) + `HandoffPacket` di `dynamic_window`.

### Kontrak Data
```json
{
  "type": "HandoffPacket",
  "schema_version": "2.0",
  "handoff_id": "ho_01J...",
  "task_id": "R3-WP03",
  "fencing_token": 7,
  "from_worker": {
    "provider": "claude-code",
    "model": "sonnet-5.5",
    "stop_reason": "quota_exhausted | manual_switch | blocked | error"
  },
  "git_state": {
    "branch": "feat/r3-wp03",
    "head_sha": "d4e5f6a",
    "dirty_files": ["crates/compiler/src/prefix.rs"],
    "last_test_status": "failed: test_prefix_determinism"
  },
  "verified_progress": [
    "Implementasi SHA-256 prefix hasher selesai",
    "Unit test budget truncation lulus (12/12)"
  ],
  "open_blockers": [
    "Urutan key HashMap pada serializer masih non-deterministik di Windows"
  ],
  "next_actions": [
    "Ganti HashMap ke BTreeMap di crates/compiler/src/prefix.rs:42",
    "Jalankan ulang cargo test --workspace"
  ],
  "prefix_hash": "sha256:9f86d08...",
  "evidence_pointers": [
    { "source_id": "src_09", "snapshot_id": "snap_01", "message_id": "msg_142" }
  ]
}
```

### Acceptance Criteria (`R3-WP03`)
* Simulasi dua worker yang mencoba menulis ke `task_id` yang sama secara paralel: worker dengan `fencing_token` lebih rendah selalu ditolak dengan error deterministik (`ERR_STALE_FENCING_TOKEN`).
* End-to-end handoff dari **Provider A → Provider B** (contoh: Claude Code → Codex) berhasil melanjutkan task dan menyelesaikan test yang gagal tanpa prompt tambahan dari user.
* Seluruh `HandoffPacket` tersimpan di Mind Place dengan relasi provenance ke sesi asal dan bisa di-inspect melalui UI2 / MPW.

---

## 5. `R3-WP04` — Token, Latency & Worker Quality/Cost Ledger

### Tujuan
Menyediakan visibilitas penuh atas ekonomi token (termasuk biaya tersembunyi), latency kompilasi, dan efektivitas tiap provider per kategori task sebagai dasar routing dan fondasi benchmark di Release 5.

### Spesifikasi Teknis
1. **End-to-End Telemetry Schema (MPW SQLite):**
   * Mencatat data di dua level: **per-turn** (`ledger_turns`) dan **per-task/run** (`ledger_runs`).
   * Memisahkan `input_tokens`, `cached_input_tokens`, `cache_write_tokens`, `output_tokens`, serta `overhead_tokens` (MCP schema, handoff generation, auto-ingestion).
   * Mencatat `compile_latency_ms` dan `mcp_roundtrip_ms` untuk setiap pemanggilan context.
2. **Worker Quality & Cost Scorecard (pola *Orka*):**
   * Setiap run yang selesai diberi label outcome: `pass_first_try`, `pass_with_rework`, `handed_off`, atau `failed`, beserta `rework_count` (berapa kali test/review gagal sebelum lolos) dan `redundant_tool_calls` (berapa kali runner membaca file/search yang sudah ada di context pack).
   * MPW menghitung metrik agregat per `(provider, model, task_category)`:
     * `cost_per_solved_task_usd`
     * `effective_cache_hit_rate`
     * `first_pass_rate`
     * `p95_compile_latency_ms`
3. **Exportable Benchmark Format:** Menyediakan perintah CLI/API export ke JSONL/CSV agar data ledger Release 3 dapat langsung dikonsumsi harness evaluasi di Release 5.

### Kontrak Data (SQLite DDL Ringkas)
```sql
CREATE TABLE ledger_runs (
  run_id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  task_category TEXT NOT NULL, -- 'refactor' | 'bugfix' | 'feature' | 'review'
  provider TEXT NOT NULL,
  model TEXT NOT NULL,
  fencing_token INTEGER NOT NULL,
  outcome TEXT NOT NULL,       -- 'pass_first_try' | 'pass_with_rework' | 'handed_off' | 'failed'
  rework_count INTEGER NOT NULL DEFAULT 0,
  redundant_tool_calls INTEGER NOT NULL DEFAULT 0,
  total_input_tokens INTEGER NOT NULL DEFAULT 0,
  total_cached_tokens INTEGER NOT NULL DEFAULT 0,
  total_output_tokens INTEGER NOT NULL DEFAULT 0,
  total_overhead_tokens INTEGER NOT NULL DEFAULT 0,
  estimated_cost_usd REAL NOT NULL DEFAULT 0.0,
  p95_compile_latency_ms INTEGER NOT NULL DEFAULT 0,
  started_at TEXT NOT NULL,
  ended_at TEXT
);

CREATE TABLE ledger_turns (
  turn_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES ledger_runs(run_id),
  turn_index INTEGER NOT NULL,
  prefix_hash TEXT NOT NULL,
  input_tokens INTEGER NOT NULL,
  cached_input_tokens INTEGER NOT NULL,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL,
  overhead_tokens INTEGER NOT NULL DEFAULT 0,
  compile_latency_ms INTEGER NOT NULL,
  mcp_calls_count INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
```

### Acceptance Criteria (`R3-WP04`)
* Rekonsiliasi token: selisih antara total token yang dilaporkan provider API/CLI dan agregat `ledger_turns` pada `ledger_runs` adalah **0%** (exact match).
* Dashboard/CLI `mpw ledger scorecard` mampu menampilkan perbandingan *cost per solved task*, *cache hit rate*, dan *first pass rate* antar provider dalam waktu **di bawah 100 ms**.
* Export JSONL valid terhadap schema evaluasi dan mencakup seluruh `overhead_tokens` (tidak ada biaya tersembunyi yang tidak tercatat).

---

## 6. Matriks Verifikasi End-to-End Release 3 (`v2.0.0`)

Release 3 dinyatakan siap rilis (`v2.0.0`) jika seluruh 4 WP lolos unit/integration test masing-masing **dan** lulus skenario *smoke test* terpadu berikut:

1. **Start Task:** User membuat task bugfix di MPW dan meng-assign ke **Claude Code** menggunakan `CompiledContextPack` (`--profile=light`).
2. **Cache Check:** Setelah 5 turn, `ledger_turns` mengonfirmasi `prefix_hash` konstan dan cache hit rate **minimal 85%**.
3. **Simulated Quota Cutoff:** MPW memicu simulasi rate-limit 5 jam pada turn ke-6 → auto-ingestion menyimpan 6 turn mentah ke Mind Place dan menerbitkan `HandoffPacket` (`fencing_token = 1`).
4. **Cross-Provider Resume:** MPW meng-assign task yang sama ke **Codex** (`fencing_token = 2`) dengan `static_prefix` yang sama + `HandoffPacket`.
5. **Completion & Audit:** Codex menyelesaikan bugfix dan meloloskan test suite tanpa user mengulang konteks; `ledger_runs` mencatat total biaya gabungan kedua provider, nol *stale write*, dan seluruh artefak sesi tertaut penuh di Mind Place.

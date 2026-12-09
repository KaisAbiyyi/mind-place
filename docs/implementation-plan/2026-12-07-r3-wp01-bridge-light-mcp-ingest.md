# Detailed Plan & Spec — `R3-WP01`: MP ↔ MPW Bridge, Light MCP Surface & Auto-Ingestion

* **Parent Spec:** [`2026-12-07-release-3-5-roadmap-and-r3-spec.md`](2026-12-07-release-3-5-roadmap-and-r3-spec.md)
* **Release / Version:** Release 3 (`v2.0.0`)
* **Depends On:** Release 1 (`v1.0.0`, `MP-R1-WP10` — `IN_PROGRESS / INTEGRATION`), Release 2 (`v1.1.0`, `MP-R2-WP01..05` — `PLANNED`)
* **Blocks:** `R3-WP02`, `R3-WP03`, `R3-WP04`
* **Absorbs / Extends (Canonical `MAIN-PLAN.md` §4):** `MP-11F` (local agent transport: stdio shim & named pipe with peer check), `MP-11L` (auto-continuity session hooks)
* **Planner:** Neon

---

## 1. Tujuan & Scope

Menyediakan jembatan lokal berlatensi rendah antara daemon `mind-place-workstation` (MPW) dan core `mind-place`, mengekspos permukaan MCP ultra-ringkas (`--profile=light`) agar definisi tool tidak membakar ribuan token per turn, serta menangkap seluruh sesi CLI runner secara verbatim & crash-safe ke immutable archive Mind Place.

### Non-Goals (`R3-WP01`)
- Tidak mengubah perilaku atau catalog `Tier::Cloud` (OAuth gateway tetap read-only dan terisolasi).
- Tidak melakukan kurasi/summarization otomatis di jalur write (itu milik `R4-WP04`).
- Tidak mengganti transport stdio MCP eksternal yang sudah dipakai klien lain.

---

## 2. Pemetaan Perubahan per Repo & Crate

### A. `KaisAbiyyi/mind-place`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/integration-core` | `src/mcp.rs`, `src/lib.rs` | Tambah enum `McpProfile { Full, Light }`, fungsi `light_catalog()`, dan tool `ToolName::HandoffRead` (`handoff_read`). | Ekspos maksimal 4 tool inti kanonis pada mode `--profile=light` dengan schema JSON < 10 KB; tetap lewat `output_boundary` (MP-SEC-11). |
| `crates/integration-core` | `src/local_ipc.rs` *(baru)*, `src/transport.rs` | Tambah listener lokal Named Pipe (Windows: `\\.\pipe\mind-place-ipc-v2-<hash>`) / Unix Domain Socket (Linux/macOS) dengan per-session bearer token + owner DACL/0600. | Jalur RPC cepat untuk `mpw-daemon` (read + local session ingest + handoff store), gagal tertutup (`fail closed`) saat vault locked atau epoch berubah. |
| `crates/archive-core` | `src/session_ingest.rs` *(baru)* | Tambah `ingest_session_batch(batch: SessionIngestBatch) -> IngestReceipt`. | Simpan batch turn mentah secara atomik & idempoten berdasarkan unique key `(session_id, sequence_no)` + verifikasi `content_sha256`. |
| `crates/state-core` | `src/agent_sessions.rs` *(baru)*, `src/lib.rs` | Tabel SQLCipher `agent_sessions` & `agent_handoffs` (migrasi skema aman). | Menyimpan metadata sesi (`session_id`, `task_id`, `provider`, `model`, `worktree_ref`, `archive_source_id`, `status`) serta pointer ke `HandoffPacket` (dipakai `R3-WP03`). |
| `src-tauri` | `src/mcp_commands.rs` *(target/ilustratif — disesuaikan dengan struktur aktual `src-tauri/src/` setelah R1/R2 mendarat)*, `src/main.rs` | Wire lifecycle `local_ipc` ke unlock/lock epoch (mati total saat Lock). | Pastikan `local_ipc` mengikuti aturan T11 & `SecurityGate` yang sama dengan `native_capture_ipc`. |

### B. `KaisAbiyyi/mind-place-workstation`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/mpw-core` | `src/ports.rs`, `src/record.rs` | Tambah trait port `MemoryBridgePort` dan struct `SessionIngestBatch`, `IngestAck`. | Memisahkan kontrak integrasi dari transport konkret agar `mpw-core` tetap 100% unit-testable tanpa daemon. |
| `crates/mpw-daemon` | `src/mp_bridge.rs` *(baru)* | Implementasi `MemoryBridgePort` via Named Pipe / UDS ke Mind Place + health check & auto-reconnect. | Komunikasi IPC, pembacaan descriptor lokal, dan injeksi konfigurasi `--profile=light` ke runner. |
| `crates/mpw-daemon` | `src/ingest_queue.rs` *(baru)* | Append-only local spool (`~/.mpw/spool/<session_id>.jsonl`) + background flusher non-blocking. | Menjamin zero-loss saat `SIGKILL`/crash/rate-limit dan latency `< 15 ms` pada hot path runner. |
| `crates/mpw-daemon` | `src/runner.rs`, `src/runtime.rs`, `src/process.rs` | Hook lifecycle CLI runners (Claude Code, Codex, Antigravity) untuk inject MCP config `--profile=light` dan stream raw turns ke `ingest_queue`. | Auto-capture transparan di semua provider yang didukung MPW. |
| `crates/mpw-cli` | `src/daemon.rs`, `src/args.rs` | Tambah subcommand diagnostik `mpw bridge status` & `mpw bridge flush`. | Inspeksi koneksi IPC, ukuran spool pending, dan manual flush untuk debugging. |

---

## 3. Spesifikasi Kontrak Teknis

### 3.1 Light MCP Surface (`--profile=light`)
Sesuai katalog MCP kanonis di `crates/integration-core/src/mcp.rs` dan aturan penamaan `verb_noun` snake_case pada `MAIN-PLAN.md` §6, mode `--profile=light` mengekspos **4 nama tool kanonis tanpa prefiks** (tidak menambahkan alias `mp_*` di `tools/list` agar tidak menggandakan entri dan menjaga schema di bawah 10 KB):
1. `context_build` — Ambil bounded context pack berdasarkan query & scope proyek.
2. `memory_search` — Cari hit relevan di archive & curated layer (dengan filter opsional).
3. `memory_fetch` — Baca pesan/window verbatim berdasarkan `(source_id, archive_id, snapshot_id, message_id)`.
4. `handoff_read` — Ambil `HandoffPacket` terbaru untuk `task_id` aktif.

**Batasan Ketat Schema:**
- Total ukuran serialisasi JSON `tools/list` (`result.tools`) wajib **< 10.240 bytes (10 KB)**.
- Deskripsi per tool maksimal 120 karakter; tidak boleh ada blok contoh panjang di dalam `inputSchema`.
- Semua parameter tetap memakai `additionalProperties: false` dan bound eksplisit (`minLength`, `maxLength`, `maximum`).

### 3.2 Kontrak `SessionIngestBatch` (IPC Write)
```json
{
  "type": "SessionIngestBatch",
  "schema_version": "2.0",
  "session_id": "sess_01J...",
  "task_id": "R3-WP01",
  "provider": "claude-code",
  "model": "sonnet-5.5",
  "worktree_ref": "feat/r3-wp01@a1b2c3d",
  "captured_at": "2026-12-07T06:00:00Z",
  "messages": [
    {
      "sequence_no": 1,
      "role": "user",
      "content": "raw verbatim payload",
      "token_usage": {
        "input": 1200,
        "cached_input": 900,
        "output": 340
      },
      "content_sha256": "e3b0c442..."
    }
  ]
}
```

**Aturan Idempotensi & Crash Recovery:**
1. Runner menulis setiap turn ke spool lokal (`fsync` per line) secara asinkron lewat channel terpisah.
2. Flusher mengirim batch ke Mind Place setiap 5 turn, setiap 10 detik idle, atau saat sesi berhenti (`Completed`, `QuotaExhausted`, `Killed`, `Error`).
3. Mind Place memverifikasi `content_sha256` tiap message; jika `(session_id, sequence_no)` sudah ada dengan hash sama → `SKIP_DUPLICATE` (idempoten); jika hash berbeda → tolak dengan `ERR_SEQUENCE_CONFLICT` (melindungi immutability).
4. Spool file lokal hanya di-truncate/hapus setelah `IngestAck` diterima dari Mind Place. Saat `mpw-daemon` restart pasca-crash, semua spool yang tersisa otomatis di-replay.

### 3.3 Keamanan & Failure Modes
- **Vault Locked:** Mind Place menolak seluruh request IPC dengan `ERR_VAULT_LOCKED`; `mpw-daemon` menahan data di spool lokal (bounded max 256 MB per workspace) dan otomatis retry setelah vault dibuka.
- **Process Isolation:** Named Pipe Windows menggunakan explicit owner-only DACL (reusing pola `native_capture_ipc`); Unix socket menggunakan mode `0600`.
- **Token Hygiene:** Session bearer token disimpan dalam `Zeroizing<String>`, tidak pernah ditulis ke argv CLI atau log.

---

## 4. Plan Eksekusi Bertahap (Task Breakdown)

1. **Step 1 — Schema & Core Archive (`mind-place`):** Implementasi `archive-core/src/session_ingest.rs` + migrasi tabel `agent_sessions` di `state-core` + unit test idempotensi & conflict detection.
2. **Step 2 — Light MCP Profile (`mind-place`):** Implementasi `McpProfile::Light`, `light_catalog()`, dan `ToolName::HandoffRead` di `integration-core/src/mcp.rs` + test ukuran `< 10 KB`.
3. **Step 3 — Local IPC Transport (`mind-place`):** Implementasi `local_ipc.rs` (Named Pipe Windows + UDS Unix) dengan epoch fencing & lock shutdown.
4. **Step 4 — MPW Bridge & Crash-Safe Spool (`MPW`):** Implementasi `MemoryBridgePort`, `mp_bridge.rs`, dan `ingest_queue.rs` dengan replay test pasca-`SIGKILL`.
5. **Step 5 — CLI Runner Hooks & Diagnostics (`MPW`):** Inject `--profile=light` untuk Claude Code, Codex, dan Antigravity di `mpw-daemon/src/runner.rs` + command `mpw bridge status/flush`.

---

## 5. Acceptance Criteria & Verification Gate

- [ ] `serde_json::to_vec(&mcp::light_catalog()).unwrap().len() < 10_240` lulus di CI (`cargo test -p mind-place-integration light_profile_schema_under_10kb`).
- [ ] `Tier::Cloud` catalog & tests tetap 100% tidak berubah (`cargo test -p mind-place-integration --test cloud_tier`).
- [ ] Semua 3 CLI runner (Claude Code, Codex, Antigravity) sukses memanggil `context_build` & `memory_fetch` lewat config yang di-inject MPW.
- [ ] Simulasi `SIGKILL` / `TerminateProcess` di turn ke-4 → restart `mpw-daemon` → 4/4 turn masuk SQLCipher Mind Place dengan `0` duplikat dan `0` korupsi.
- [ ] Replay batch yang sama dua kali mengembalikan `duplicates_skipped == N`, dan replay dengan payload berbeda pada `sequence_no` sama ditolak (`ERR_SEQUENCE_CONFLICT`).
- [ ] Overhead latency `ingest_queue.push()` pada hot path runner terukur **p95 < 15 ms**.

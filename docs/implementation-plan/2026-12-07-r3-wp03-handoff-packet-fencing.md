# Detailed Plan & Spec — `R3-WP03`: Provider-Agnostic Handoff Packet & Fencing

* **Parent Spec:** [`2026-12-07-release-3-5-roadmap-and-r3-spec.md`](2026-12-07-release-3-5-roadmap-and-r3-spec.md)
* **Release / Version:** Release 3 (`v2.0.0`)
* **Depends On:** `R3-WP01`, `R3-WP02`
* **Blocks:** `R3-WP04` (handoff cost & outcome attribution), Release 5 (`R5-WP02` cross-provider suite)
* **Extends (Canonical `MAIN-PLAN.md` §4 & R2):** `MP-R2-WP04` / `MP-WS-02` & `MP-WS-03` — memperluas kontrak Workspace R2 (atomic claims dengan lease + fencing token dan hand-off brief ke agen) ke level `mpw-daemon` multi-provider dengan `HandoffPacket` terstruktur & immutable di Mind Place
* **Planner:** Neon

---

## 1. Tujuan & Scope

Menjamin perpindahan eksekusi task antar provider CLI (mis. Claude Code terkena limit 5 jam lalu diambil alih Codex atau Antigravity CLI) berjalan **lossless, atomic, dan bebas race condition** dengan dua pilar:
1. **Exact-Once Claim & Monotonic Fencing Token** (diadopsi dari pola `ai-memory` dan diperketat dengan lease MPW).
2. **Structured Immutable `HandoffPacket`** yang tersimpan di Mind Place dengan provenance pointer langsung ke sesi asal, sehingga worker penerus cukup memuat `static_prefix` yang sama + `HandoffPacket` di `dynamic_window`.

### Non-Goals (`R3-WP03`)
- Tidak mengotomatisasi pemecahan konflik `git merge` antar branch berbeda (tiap task tetap berjalan di satu git worktree terisolasi milik `mpw-daemon/src/worktree.rs`).
- Tidak mengandalkan ringkasan naratif bebas tanpa verifikasi state git & test.

---

## 2. Pemetaan Perubahan per Repo & Crate

### A. `KaisAbiyyi/mind-place-workstation`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/mpw-core` | `src/claims.rs`, `src/status.rs`, `src/error.rs` | Tambah `fencing_token: u64` (monoton naik per `task_id`), state transisi `HANDOFF_PENDING`, dan error deterministik `MpwError::StaleFencingToken`. | Menjamin hanya pemegang lease terbaru yang boleh menulis state task, commit handoff, atau menutup task. |
| `crates/mpw-core` | `src/handoff.rs` *(baru)*, `src/store.rs`, `src/op_log.rs` | Struct `HandoffPacket`, validator schema, dan pencatatan event `HandoffIssued` / `HandoffClaimed` di `op_log`. | Serialisasi state faktual (git state, verified progress, open blockers, next actions, evidence pointers). |
| `crates/mpw-daemon` | `src/runner.rs`, `src/worktree.rs`, `src/runtime.rs` | Heartbeat lease manager, auto-extractor git/test state saat stop (`quota_exhausted`, `manual_switch`, `error`, `lease_expired`), dan auto-persist `HandoffPacket` ke Mind Place via `mp_bridge`. | Membangkitkan handoff secara otomatis meski runner mati mendadak atau kena rate-limit. |
| `crates/mpw-cli` | `src/task.rs`, `src/loop_cmd.rs` | Tambah command `mpw task handoff <task_id> --to <provider>` dan `mpw task inspect-handoff <task_id>`. | Memungkinkan perpindahan manual antar provider maupun inspeksi paket handoff sebelum resume. |

### B. `KaisAbiyyi/mind-place`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/state-core` | `src/agent_sessions.rs` | Tambah `store_handoff_packet` (validasi monotonic `fencing_token` per `task_id`) & `read_latest_handoff(task_id)`. | Persistensi immutable `HandoffPacket` di SQLCipher dengan relasi foreign key ke `agent_sessions`. |
| `crates/integration-core` | `src/local_ipc.rs`, `src/mcp.rs` | Implementasi RPC `handoff_write` (daemon-only via local IPC) dan tool MCP `handoff_read` (read-only bagi runner). | Runner dapat membaca paket handoff secara terverifikasi tanpa diberi hak tulis langsung ke database. |

---

## 3. Spesifikasi Kontrak Teknis

### 3.1 State Machine Claim & Fencing Token
```text
OPEN ──(claim: token=N)──► ACTIVE(token=N)
                             │
         ┌───────────────────┼────────────────────┐
         ▼ (complete)        ▼ (quota/switch/ttl) ▼ (fatal)
       DONE            HANDOFF_PENDING          BLOCKED
                             │
                             └──(claim: token=N+1)──► ACTIVE(token=N+1)
```

**Invarian Fencing:**
1. `fencing_token` disimpan persisten di `mpw-core` store dan direplikasi saat menulis ke Mind Place.
2. Setiap operasi mutasi (`heartbeat`, `record_turn`, `emit_handoff`, `complete_task`) wajib menyertakan `fencing_token`.
3. Jika `incoming_token < current_active_token` (atau lease sudah `expired` / `HANDOFF_PENDING`):
   - Mutasi langsung ditolak dengan kode error `ERR_STALE_FENCING_TOKEN`.
   - Tidak ada perubahan file state, tidak ada penulisan handoff, dan kejadian dicatat di `op_log` sebagai audit anomali.
4. Heartbeat default setiap 15 detik dengan lease TTL 60 detik (dapat dikonfigurasi).

### 3.2 Kontrak `HandoffPacket`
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
    "session_id": "sess_01J...",
    "stop_reason": "quota_exhausted"
  },
  "git_state": {
    "branch": "feat/r3-wp03",
    "head_sha": "d4e5f6a",
    "dirty_files": ["crates/mpw-core/src/compiler/prefix.rs"],
    "diff_sha256": "4b227777...",
    "last_test_command": "cargo test -p mpw-core",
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
    "Ganti HashMap ke BTreeMap di crates/mpw-core/src/compiler/prefix.rs:42",
    "Jalankan ulang cargo test -p mpw-core"
  ],
  "prefix_hash": "sha256:9f86d08...",
  "evidence_pointers": [
    {
      "source_id": "src_09",
      "snapshot_id": "snap_01",
      "message_id": "msg_142"
    }
  ]
}
```

### 3.3 Dual-Path Handoff Extraction (Graceful vs. Forced Stop)
- **Graceful Switch (`manual_switch` / soft quota warning):** Runner diminta mengisi `verified_progress`, `open_blockers`, dan `next_actions` dalam format JSON terstruktur, lalu MPW menimpa `git_state` langsung dari git worktree faktual (model tidak boleh memalsukan `head_sha`, `dirty_files`, atau `last_test_status`).
- **Forced Stop (`quota_exhausted` mendadak / crash / TTL expired):** `mpw-daemon` membangun `HandoffPacket` secara lokal tanpa panggilan LLM tambahan—mengambil `git_state` dari worktree, status test terakhir dari runner log, `prefix_hash` terakhir, dan menunjuk 3 turn terakhir sesi di Mind Place melalui `evidence_pointers`.

---

## 4. Plan Eksekusi Bertahap (Task Breakdown)

1. **Step 1 — Monotonic Fencing di `mpw-core`:** Tambah `fencing_token` ke `claims.rs`, state `HANDOFF_PENDING` di `status.rs`, dan guard penolakan `ERR_STALE_FENCING_TOKEN` di seluruh jalur write `store.rs`.
2. **Step 2 — Immutable Handoff Storage (`mind-place`):** Implementasi `store_handoff_packet` dan `read_latest_handoff` di `state-core`, plus endpoint `handoff_write` (IPC) dan `handoff_read` (Light MCP).
3. **Step 3 — Dual-Path Extractor & Heartbeat (`mpw-daemon`):** Implementasi lease heartbeat, detector quota cutoff/crash, dan deterministic `git_state` capture di `runner.rs` + `worktree.rs`.
4. **Step 4 — Compiler & CLI Wiring (`MPW`):** Hubungkan `read_latest_handoff` ke Slot 1 `dynamic_window` (`R3-WP02`) dan tambah `mpw task handoff` + `mpw task inspect-handoff`.

---

## 5. Acceptance Criteria & Verification Gate

- [ ] **Split-Brain / Stale Write Test:** Simulasi dua worker (token `N` dan `N+1`) mencoba menulis state & handoff ke `task_id` yang sama secara paralel → worker token `N` 100% ditolak dengan `ERR_STALE_FENCING_TOKEN` dan tidak mengotori state maupun archive.
- [ ] **Forced Cutoff Recovery:** Simulasi quota cutoff mendadak tanpa panggilan LLM tambahan tetap menghasilkan `HandoffPacket` valid dengan `git_state` & `evidence_pointers` akurat dalam waktu `< 200 ms`.
- [ ] **Cross-Provider Continuity:** Skenario end-to-end **Claude Code → Codex** (dan sebaliknya) berhasil menyelesaikan failing unit test yang ditinggalkan worker pertama tanpa user mengetik ulang konteks atau spesifikasi.
- [ ] **Provenance Audit:** Setiap `HandoffPacket` tersimpan immutable di Mind Place dengan tautan valid ke `session_id` dan `archive_source_id` sesi asal.

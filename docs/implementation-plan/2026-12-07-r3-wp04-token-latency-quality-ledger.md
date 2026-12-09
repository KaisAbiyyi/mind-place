# Detailed Plan & Spec — `R3-WP04`: Token, Latency & Worker Quality/Cost Ledger

* **Parent Spec:** [`2026-12-07-release-3-5-roadmap-and-r3-spec.md`](2026-12-07-release-3-5-roadmap-and-r3-spec.md)
* **Release / Version:** Release 3 (`v2.0.0`)
* **Depends On:** `R3-WP01`, `R3-WP02`, `R3-WP03`
* **Blocks:** Release 5 (`R5-WP01`, `R5-WP02`, `R5-WP03` benchmark & regression gate)
* **Extends (Canonical `MAIN-PLAN.md`):** Keputusan retensi metadata pemakaian token/model/waktu (`MP-NEW-B`, diterjemahkan ke `MP-GW-01` di `MAIN-PLAN.md` §4.4) — seluruh ledger/scorecard dieksekusi di MPW tanpa menambahkan UI dasbor pemakaian ke aplikasi Mind Place
* **Planner:** Neon

---

## 1. Tujuan & Scope

Memperluas modul ledger MPW menjadi sistem akuntansi token dan performa agentic yang **transparan end-to-end** (termasuk seluruh *hidden overhead*: MCP schema, handoff serialization, ingestion/curation) sekaligus mengadopsi pola **Worker Quality + Cost Ledger** (pola *Orka*) agar MPW tahu secara objektif provider mana yang paling hemat dan paling tinggi `first_pass_rate`-nya untuk tiap kategori task.

### Non-Goals (`R3-WP04`)
- Tidak melakukan *auto-routing* penuh berbasis ML di `v2.0.0` (di `v2.0.0`, scorecard bersifat rekomendatif / advisory; auto-routing bisa memakai data ini di rilis selanjutnya).
- Tidak mengirim telemetry ke server eksternal (100% lokal di SQLite MPW).

---

## 2. Pemetaan Perubahan per Repo & Crate

### A. `KaisAbiyyi/mind-place-workstation`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/mpw-core` | `src/ledger.rs`, `src/ledger/*` | Migrasi skema SQLite MPW (`ledger_runs`, `ledger_turns`, `ledger_pricing_snapshots`), kalkulasi agregat `ScorecardRow`, dan validator rekonsiliasi 0% drift. | Model data & agregasi metrik biaya, cache hit rate, latency p95, dan rework/quality score. |
| `crates/mpw-core` | `src/acceptance.rs`, `src/reviewer.rs` | Emit event outcome (`pass_first_try`, `pass_with_rework`, `handed_off`, `failed`) + `rework_count` ke ledger saat task/review selesai. | Menghubungkan kualitas hasil kerja dengan biaya token secara langsung. |
| `crates/mpw-daemon` | `src/runner.rs`, `src/runtime.rs` | Tangkap token usage real dari output JSON/stream tiap CLI runner, hitung `overhead_tokens` (MCP schema + handoff + ingest), dan deteksi `redundant_tool_calls`. | Pencatatan per-turn yang presisi tanpa biaya tersembunyi. |
| `crates/mpw-cli` | `src/ledger.rs`, `src/render.rs` | Tambah `mpw ledger scorecard`, `mpw ledger run <run_id>`, dan `mpw ledger export --format jsonl|csv`. | CLI reporting cepat (`< 100 ms`) dan ekspor langsung untuk harness evaluasi Release 5. |
| `ui` | `ui/src/*` *(opsional ringan di v2.0.0)* | Endpoint HTTP lokal di `mpw-daemon/src/http.rs` untuk membaca scorecard JSON agar UI workstation dapat menampilkan metrik tanpa query DB langsung. | Menjaga kontrak UI tetap tipis dan non-blocking. |

---

## 3. Spesifikasi Kontrak Teknis

### 3.1 Skema SQLite MPW (`ledger_runs` & `ledger_turns`)
```sql
CREATE TABLE IF NOT EXISTS ledger_runs (
  run_id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  task_category TEXT NOT NULL,       -- 'refactor' | 'bugfix' | 'feature' | 'review' | 'research'
  provider TEXT NOT NULL,            -- 'claude-code' | 'codex' | 'antigravity'
  model TEXT NOT NULL,
  fencing_token INTEGER NOT NULL,
  outcome TEXT NOT NULL,             -- 'pass_first_try' | 'pass_with_rework' | 'handed_off' | 'failed'
  rework_count INTEGER NOT NULL DEFAULT 0,
  redundant_tool_calls INTEGER NOT NULL DEFAULT 0,
  total_input_tokens INTEGER NOT NULL DEFAULT 0,
  total_cached_tokens INTEGER NOT NULL DEFAULT 0,
  total_cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  total_output_tokens INTEGER NOT NULL DEFAULT 0,
  total_overhead_tokens INTEGER NOT NULL DEFAULT 0,
  estimated_cost_usd REAL NOT NULL DEFAULT 0.0,
  p50_compile_latency_ms INTEGER NOT NULL DEFAULT 0,
  p95_compile_latency_ms INTEGER NOT NULL DEFAULT 0,
  started_at TEXT NOT NULL,
  ended_at TEXT
);

CREATE TABLE IF NOT EXISTS ledger_turns (
  turn_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES ledger_runs(run_id) ON DELETE CASCADE,
  turn_index INTEGER NOT NULL,
  prefix_hash TEXT NOT NULL,
  input_tokens INTEGER NOT NULL,
  cached_input_tokens INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL,
  overhead_tokens INTEGER NOT NULL DEFAULT 0,
  overhead_breakdown_json TEXT NOT NULL DEFAULT '{}', -- {"mcp_schema":..., "handoff":..., "ingest":...}
  compile_latency_ms INTEGER NOT NULL DEFAULT 0,
  mcp_roundtrip_ms INTEGER NOT NULL DEFAULT 0,
  mcp_calls_count INTEGER NOT NULL DEFAULT 0,
  redundant_calls_count INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  UNIQUE(run_id, turn_index)
);

CREATE INDEX IF NOT EXISTS idx_ledger_runs_scorecard
  ON ledger_runs(provider, model, task_category, outcome);
CREATE INDEX IF NOT EXISTS idx_ledger_turns_run
  ON ledger_turns(run_id, turn_index);
```

### 3.2 Definisi Metrik & Formula Baku
1. **Effective Prompt Cache Hit Rate:**
   $$\text{cache\_hit\_rate} = \frac{\sum \text{cached\_input\_tokens}}{\sum (\text{input\_tokens} + \text{cached\_input\_tokens})}$$
2. **Cost per Solved Task (`$/task`):**
   - Menggabungkan biaya **seluruh run** yang menyentuh `task_id` tersebut (termasuk run yang `handed_off` atau `failed` sebelum akhirnya `pass_*`), bukan hanya run terakhir yang berhasil.
   - Menggunakan tabel pricing lokal terversi (`pricing.toml` / snapshot di ledger) untuk input, cached input, cache write, dan output.
3. **Redundant Tool-Call Detection:**
   - Sebuah tool call (mis. `read_file` atau `memory_fetch` / `memory_search`) dihitung sebagai `redundant` apabila target file/span atau `(source_id, message_id)` yang diminta sudah dikirim utuh di `CompiledContextPack` pada turn yang sama atau turn sebelumnya dengan `prefix_hash` identik tanpa perubahan file.
4. **First Pass Rate:**
   $$\text{first\_pass\_rate} = \frac{\text{count}(\text{outcome} = \text{pass\_first\_try})}{\text{count}(\text{completed tasks})}$$

### 3.3 Format Ekspor Evaluasi (`mpw ledger export --format jsonl`)
Setiap baris JSONL merepresentasikan satu *task lifecycle* lengkap (termasuk chain multi-provider jika terjadi handoff):
```json
{
  "schema_version": "2.0",
  "task_id": "R3-WP02",
  "task_category": "feature",
  "solved": true,
  "handoff_count": 1,
  "providers_used": ["claude-code", "codex"],
  "total_tokens": {
    "input": 18400,
    "cached_input": 42100,
    "cache_write": 4200,
    "output": 5300,
    "overhead": 1850
  },
  "effective_cache_hit_rate": 0.872,
  "redundant_tool_calls": 1,
  "rework_count": 0,
  "p95_compile_latency_ms": 112,
  "total_cost_usd": 0.148
}
```

---

## 4. Plan Eksekusi Bertahap (Task Breakdown)

1. **Step 1 — Ledger Schema & Reconciliation (`mpw-core`):** Tambah migrasi tabel `ledger_runs` & `ledger_turns`, fungsi transactional `append_turn_and_reconcile` agar agregat `ledger_runs` selalu exact-match dengan `SUM(ledger_turns)`.
2. **Step 2 — Runner Usage & Overhead Parsers (`mpw-daemon`):** Implementasi parser token usage untuk output stream Claude Code, Codex, dan Antigravity + kalkulasi `overhead_breakdown_json` & `redundant_tool_calls`.
3. **Step 3 — Quality Outcome Hooks (`mpw-core`):** Sambungkan `acceptance.rs` dan `reviewer.rs` untuk menulis `outcome` dan `rework_count` secara deterministik.
4. **Step 4 — Scorecard CLI, HTTP Endpoint & JSONL Export (`mpw-cli`, `mpw-daemon`):** Implementasi `mpw ledger scorecard`, `mpw ledger export`, dan endpoint read-only di `http.rs` + benchmark query `< 100 ms` pada 10.000 runs.

---

## 5. Acceptance Criteria & Verification Gate

- [ ] **0% Reconciliation Drift:** Automated invariant test memverifikasi `ledger_runs.total_* == SUM(ledger_turns.*)` untuk semua kolom token pada setiap run (normal, handoff, maupun crash-recovered).
- [ ] **Zero Hidden Overhead:** Verifikasi bahwa perubahan ukuran MCP schema (`--profile=light` vs `--profile=full`) langsung tercermin terukur di `overhead_breakdown_json.mcp_schema`.
- [ ] **Cross-Provider Task Rollup:** Task yang dikerjakan lewat 2 run (Claude → handoff → Codex) dihitung sebagai 1 task dalam `cost_per_solved_task_usd` dengan total biaya gabungan kedua provider.
- [ ] **Scorecard Latency:** `mpw ledger scorecard` pada database sintetis berisi 10.000 runs dan 100.000 turns selesai dalam **< 100 ms**.
- [ ] **Export Validity:** Output `mpw ledger export --format jsonl` lolos validasi schema JSON dan siap dikonsumsi langsung oleh harness evaluasi Release 5.

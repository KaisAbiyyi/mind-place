# Detailed Plan & Spec — `R3-WP02`: Cache-Aware Context Compiler

* **Parent Spec:** [`2026-12-07-release-3-5-roadmap-and-r3-spec.md`](2026-12-07-release-3-5-roadmap-and-r3-spec.md)
* **Release / Version:** Release 3 (`v2.0.0`)
* **Depends On:** `R3-WP01`
* **Blocks:** `R3-WP03`, `R3-WP04` (telemetry integrasi)
* **Absorbs / Extends (Canonical `MAIN-PLAN.md` §4):** `MP-11O` (cache-stable context packs: byte-stable serialization), `MP-11A` (Resume Pack)
* **Planner:** Neon

---

## 1. Tujuan & Scope

Menaikkan kualitas dan efisiensi token lintas provider dengan meng-upgrade Context Compiler di MPW menjadi arsitektur **2-Layer Cache-Aware**:
1. **`static_prefix` (Cache-Frozen):** Deterministik byte-per-byte agar *prompt prefix cache* (Anthropic, OpenAI, Gemini) terjaga di atas 85% sepanjang sesi multi-turn.
2. **`dynamic_window` (Token-Budgeted):** Jendela konteks dinamis dengan alokasi kuota keras (handoff + provenance evidence + active diff/errors) yang tidak pernah menembus plafon token.

### Non-Goals (`R3-WP02`)
- Tidak menambahkan embedding vector atau semantic reranker (itu milik `R4-WP03`).
- Tidak mengubah format storage raw archive Mind Place.

---

## 2. Pemetaan Perubahan per Repo & Crate

### A. `KaisAbiyyi/mind-place-workstation`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/mpw-core` | `src/compiler.rs` → refactor menjadi `src/compiler/{mod,prefix,window,budget,tokenizer}.rs` | Pecah compiler menjadi 2-layer pipeline deterministik + `BTreeMap` canonical serializer + SHA-256 `prefix_hash`. | Menghasilkan `CompiledContextPack` yang 100% reproducible across Windows/Linux dan taat `max_total_tokens`. |
| `crates/mpw-core` | `src/distiller.rs`, `src/materialize.rs` | Integrasikan output `CompiledContextPack` ke prompt materializer per-provider (Claude Code, Codex, Antigravity) dengan posisi `static_prefix` selalu paling awal. | Menjaga batas prefix cache tidak tergeser oleh metadata dinamis. |
| `crates/mpw-daemon` | `src/runtime.rs`, `src/mp_bridge.rs` | Tambah `ContextCompilerService` yang memanggil `context_build` & curated decision nodes dari Mind Place, cache hasil `static_prefix` di memori per `(task_id, prefix_hash)`. | Menekan latency kompilasi dan mencatat `compile_latency_ms` ke telemetry. |
| `crates/mpw-cli` | `src/compile.rs`, `src/context.rs` | Tambah opsi `mpw compile --inspect-prefix`, `--budget <tokens>`, `--refresh-prefix`, dan output JSON `CompiledContextPack`. | Memudahkan audit byte-determinism dan token split secara lokal. |

### B. `KaisAbiyyi/mind-place`
| Crate | File / Modul | Perubahan | Tanggung Jawab |
| :--- | :--- | :--- | :--- |
| `crates/index-core` | `src/context.rs` | Tambah filter opsional `exclude_node_ids: Vec<String>` & `exclude_source_ids: Vec<String>` pada `ContextRequest`. | Mencegah `dynamic_window` mengulang node/spec yang sudah dimuat di `static_prefix` (nol duplikasi token). |
| `crates/integration-core` | `src/lib.rs`, `src/mcp.rs` | Ekspos `exclude_node_ids` di schema `context_build` (tetap menjaga total Light MCP schema `< 10 KB`). | Memungkinkan MPW melakukan deduplikasi kontekstual langsung di sisi query Mind Place. |

---

## 3. Spesifikasi Kontrak Teknis

### 3.1 Layer 1 — `static_prefix` (Cache-Frozen)
Urutan rendering **wajib deterministik** dan tidak boleh mengandung nilai dinamis (`timestamp`, `run_id`, `turn_index`, `UUID` acak):
1. `[SECTION:TASK_SPEC]` — Potongan `SPEC.md` / deskripsi task aktif (di-normalize LF `\n` di semua OS).
2. `[SECTION:PROJECT_INVARIANTS]` — Daftar curated nodes bertipe `decision` / `invariant` / `rule` dari Mind Place, diurutkan leksikografis berdasarkan `(canonical_key, current_rev)`.
3. `[SECTION:REPO_MAP]` — Peta struktur file/crate relevan, diurutkan leksikografis dengan path slash `/` (bukan backslash Windows `\` agar hash cross-OS identik).

**Aturan Hashing & Invalidation:**
- `prefix_hash = "sha256:" + hex(sha256(static_prefix.rendered_text.as_bytes()))`.
- Selama sesi aktif, `static_prefix` di-pin ke `prefix_hash` awal.
- Rebuild `static_prefix` hanya dipicu oleh: (a) perubahan hash file `SPEC.md` yang di-track, (b) perubahan `node_revisions` eksplisit, atau (c) perintah manual `mpw compile --refresh-prefix`.

### 3.2 Layer 2 — `dynamic_window` (Token-Budgeted)
Sisa budget = `remaining = max_total_tokens.saturating_sub(static_prefix_tokens)`.
Jika `static_prefix_tokens > max_total_tokens * 0.65`, compiler mengeluarkan warning `PREFIX_BUDGET_PRESSURE` dan memangkas bagian `REPO_MAP` terlebih dahulu (tidak pernah memotong `TASK_SPEC` secara diam-diam).

Alokasi default untuk `remaining`:
| Slot | Porsi Default | Sumber Data | Aturan Overflow / Spillover |
| :--- | :--- | :--- | :--- |
| **1. Active Handoff** | 40% | `HandoffPacket` terbaru (jika sesi lanjutan) | Jika bukan sesi lanjutan (0 token), 100% jatahnya mengalir ke Slot 2 (Evidence). |
| **2. Provenance Evidence** | 40% (+ spillover Slot 1) | `context_build` dengan `exclude_node_ids` | Di-pack per excerpt utuh; excerpt terakhir yang melampaui sisa budget dipotong pada batas kalimat + penanda `[truncated]`. |
| **3. Active Diff & Errors** | 20% | `git diff --stat` + tail log error test terakhir | Prioritaskan file yang sedang dirty & baris error pertama + terakhir. |

### 3.3 Kontrak `CompiledContextPack`
```json
{
  "type": "CompiledContextPack",
  "schema_version": "2.0",
  "task_id": "R3-WP02",
  "prefix_hash": "sha256:9f86d08...",
  "token_budget": {
    "max_total_tokens": 12000,
    "static_prefix_tokens": 4200,
    "dynamic_window_tokens": 3150,
    "slot_usage": {
      "handoff_tokens": 980,
      "evidence_tokens": 1620,
      "diff_error_tokens": 550
    }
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

### 3.4 Provider Prompt Adapter Rules
- **Claude Code:** Tempatkan `static_prefix` di blok system/context dengan cache breakpoint tepat di akhir `static_prefix`; `dynamic_window` masuk sebagai turn-scoped context block setelahnya.
- **Codex / Antigravity CLI:** Pastikan urutan segmen prompt menempatkan `static_prefix` pada posisi indeks 0 tanpa prefix tanggal/waktu di atasnya, sehingga implicit prefix caching provider selalu hit.

---

## 4. Plan Eksekusi Bertahap (Task Breakdown)

1. **Step 1 — Deduplication Filter (`mind-place`):** Tambah `exclude_node_ids` pada `index-core/src/context.rs` dan wire ke `context_build`.
2. **Step 2 — Deterministic Prefix Builder (`MPW`):** Implementasi `mpw-core/src/compiler/prefix.rs` dengan `BTreeMap`, LF normalization, slash path normalization, dan SHA-256 hasher.
3. **Step 3 — Token Budget Allocator & Dynamic Window (`MPW`):** Implementasi `budget.rs`, `window.rs`, dan `tokenizer.rs` (fast conservative estimator + provider-specific calibration factor).
4. **Step 4 — Daemon Cache & Materializer (`MPW`):** Hubungkan ke `mpw-daemon/src/runtime.rs` dan `mpw-core/src/materialize.rs`, serta CLI `mpw compile --inspect-prefix`.
5. **Step 5 — Scale & Determinism Benchmark:** Uji latency kompilasi melawan archive 100.000 dokumen (corpus `MP-10C`).

---

## 5. Acceptance Criteria & Verification Gate

- [ ] **Byte-for-Byte Determinism:** 10 eksekusi berurutan pada repo & revision state sama di Windows dan Linux menghasilkan `prefix_hash` dan `static_prefix.rendered_text` 100% identik.
- [ ] **Hard Budget Guarantee:** Property/fuzz test pada budget 2.000, 8.000, 12.000, dan 32.000 token selalu memenuhi `static_prefix_tokens + dynamic_window_tokens <= max_total_tokens`.
- [ ] **Zero Duplicate Content:** Node yang sudah masuk `static_prefix.node_revisions` tidak pernah muncul kembali di `dynamic_window.excerpts`.
- [ ] **Cache Hit Rate:** Pada simulasi coding 10-turn berturut-turut, `static_prefix` menghasilkan prompt cache hit rate **>= 85%**.
- [ ] **Scale Latency:** Pada archive skala 100.000 dokumen (`MP-10C`), `compile_latency_ms` tercatat **p95 < 250 ms**.

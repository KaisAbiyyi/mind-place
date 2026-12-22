# `R3-WP04` — Catatan token, waktu, dan hasil kerja per task

* **Parent:** [Roadmap dan master spec R3](2026-12-07-release-3-5-roadmap-and-r3-spec.md) · **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md)
* **Status:** PROPOSED. Planner awal: Neon (2026-12-07). Revisi: Claude Opus 5.6 (2026-12-22).
* **Prasyarat:** langkah 1–4 butuh `R3-WP01` saja dan bisa mulai paralel dengan WP02. Rollup handoff (langkah 5) butuh `R3-WP03`.
* **Membuka:** `R5-WP01`, `R5-WP02`, `R5-WP03`. **Gate:** C + L. **Repo:** hanya MPW.
* **Batas owner:** Mind Place tidak mendapat dashboard pemakaian (`MP-NEW-B`). Semua di MPW, lokal.

## 1. Hasil

Untuk tiap task, gw bisa melihat total token, waktu, perkiraan biaya, berapa kali diulang, dan apakah hasilnya lolos, termasuk kalau task itu berpindah provider. Angka yang tidak diketahui ditulis "tidak diketahui", bukan nol.

**Di luar scope:** memilih provider otomatis, mengirim telemetry keluar, dan menyimpan isi prompt di ledger.

## 2. Koreksi terhadap versi 7 Desember

| Rencana lama | Masalah | Keputusan |
| --- | --- | --- |
| Tabel baru `ledger_runs` | Ledger MPW (WP10) sudah menyimpan satu baris per dispatch | Migrasi: tabel `ledger` tetap, tambah `ledger_turns` |
| Cache hit = `cached ÷ (input + cached)` | Salah untuk Codex (input sudah termasuk cache, jadi dihitung dua kali) dan mengabaikan `cache_creation` untuk Claude | Rumus tunggal di WP02 §3.4 |
| `DEFAULT 0` untuk semua token | Usage yang hilang berubah jadi nol dan terlihat gratis | `NULL` = tidak dilaporkan |
| "0% drift": total run = jumlah turn | Selalu benar kalau total dihitung dari turn | Rekonsiliasi dengan **total akhir dari provider** |
| `overhead` ditambahkan ke total | Schema dan handoff sudah ada di dalam `input`, jadi terhitung dua kali | Overhead adalah **rincian perkiraan**, tidak pernah dijumlahkan |
| `estimated_cost_usd` seolah tagihan | Banyak pemakaian lewat langganan | Diberi nama "perkiraan harga API", dengan tanggal tarif |
| Scorecard langsung membandingkan provider | Task berbeda tingkat sulitnya, dan jumlah sampel kecil | Tampilkan jumlah sampel; tanpa peringkat di bawah 20 task per kategori |

## 3. Desain

### 3.1 Data

`ledger` mendapat kolom lewat migrasi: `task_category`, `outcome`, `reconciliation`, `handoff_from`. Tabel baru:

```sql
CREATE TABLE ledger_turns (
  dispatch_id TEXT NOT NULL,
  turn_index INTEGER NOT NULL CHECK (turn_index >= 0),
  prefix_hash TEXT,
  input_tokens INTEGER CHECK (input_tokens >= 0),            -- NULL = tidak dilaporkan
  cached_tokens INTEGER CHECK (cached_tokens >= 0),
  cache_creation_tokens INTEGER CHECK (cache_creation_tokens >= 0),
  output_tokens INTEGER CHECK (output_tokens >= 0),
  mcp_calls INTEGER NOT NULL DEFAULT 0,
  mcp_wait_ms INTEGER NOT NULL DEFAULT 0,
  gap_since_prev_ms INTEGER,
  PRIMARY KEY (dispatch_id, turn_index)
) STRICT;
```

Angka disimpan persis seperti yang dilaporkan provider. Normalisasi dilakukan saat membaca, di satu fungsi, dan `provider` menentukan rumusnya.

Tarif disimpan sebagai snapshot bertanggal di `.mindplace/ledger.json`. Tarif baru tidak mengubah biaya run lama.

### 3.2 Rekonsiliasi

| Status | Arti |
| --- | --- |
| `MATCHED` | jumlah turn = total akhir provider |
| `MISMATCH` | keduanya ada tetapi berbeda; selisih ditampilkan, total provider yang dipakai |
| `TOTAL_ONLY` | provider hanya memberi total akhir |
| `PARTIAL` | sesi mati sebelum total akhir; jumlah turn dipakai sebagai batas bawah |
| `MISSING` | tidak ada data |

### 3.3 Hasil kerja

`outcome` ditentukan mesin, tidak oleh laporan agent: `pass_first_try` jika gate acceptance dan review lolos tanpa `rework`; `pass_with_rework`; `handed_off`; `failed`; `blocked_provider` (limit atau gangguan provider). `blocked_provider` tidak dihitung sebagai kegagalan kualitas, tetapi biayanya tetap masuk task.

Biaya per task selesai = biaya **semua** dispatch task itu ÷ jumlah task selesai. Kalau satu dispatch tidak punya data, hasilnya ditulis "minimal X", bukan X.

### 3.4 Panggilan berulang

Dihitung hanya untuk kasus yang bisa dibuktikan: tool Mind Place dengan argumen ternormalisasi sama, dalam sesi sama, tanpa perubahan revisi. Membaca ulang file **tidak** dihitung sebagai pemborosan, karena agent sering perlu membacanya lagi setelah edit atau pemadatan konteks.

### 3.5 Keamanan

- Ledger tidak menyimpan prompt, jawaban, path absolut, query, atau argumen tool. Panggilan berulang memakai hash berkunci yang dibuang saat sesi selesai.
- Endpoint HTTP hanya baca, loopback, dengan cek Host dan Origin yang ada. Ekspor hanya ke path yang diberikan user di CLI.
- Judul task tidak ikut ekspor kecuali user menambah `--with-titles`.
- Ekspor CSV menetralkan sel yang diawali `=`, `+`, `-`, atau `@`.

## 4. Cara mengerjakan

| Langkah | Isi | Selesai jika |
| --- | --- | --- |
| 1 | Fixture output asli yang sudah dibersihkan per CLI dan versi: normal, mati di tengah, tanpa usage, ganti model | fixture + total yang dihitung tangan |
| 2 | Migrasi ledger, dengan salinan DB lama sebagai test | A01, A02 |
| 3 | Parser per turn dan rekonsiliasi | A03–A06 |
| 4 | Outcome dari gate dan review | A07 |
| 5 | Rollup lintas dispatch, scorecard, ekspor | A08–A12 |

## 5. Acceptance

- [ ] `R3-WP04-A01` (C): DB ledger versi sekarang dimigrasi → semua entry lama terbaca dengan angka sama; dijalankan dua kali tidak mengubah apa pun.
- [ ] `R3-WP04-A02` (C): proses mati saat migrasi atau saat menulis turn → DB terbuka lagi, tidak ada turn dobel.
- [ ] `R3-WP04-A03` (C): untuk semua fixture, token ternormalisasi = hitungan tangan, **selisih 0**. Termasuk kasus Claude dengan `cache_creation` dan Codex dengan cache hit.
- [ ] `R3-WP04-A04` (C): usage hilang → `NULL` dan "tidak diketahui" di CLI, JSON, dan ekspor. Tidak pernah `0`.
- [ ] `R3-WP04-A05` (C): total provider sengaja dibuat beda → `MISMATCH` dengan selisih yang benar.
- [ ] `R3-WP04-A06` (C): overhead berubah tidak mengubah total token atau biaya; labelnya "perkiraan".
- [ ] `R3-WP04-A07` (C): agent mengaku lulus padahal gate gagal → bukan `pass_*`.
- [ ] `R3-WP04-A08` (C): task Claude → handoff → Codex = 1 task, biaya = jumlah keduanya. Satu dispatch tanpa data → "minimal".
- [ ] `R3-WP04-A09` (C): kategori dengan < 20 task tidak menampilkan peringkat, hanya angka dan jumlah sampel.
- [ ] `R3-WP04-A10` (C): canary di prompt, query, path, dan judul tidak ada di DB maupun ekspor default; ekspor lolos validasi JSON Schema.
- [ ] `R3-WP04-A11` (C, `TARGET`): scorecard pada 10.000 dispatch dan 100.000 turn p95 ≤ 100 ms (proses CLI hidup), dan ≤ 300 ms termasuk start proses.
- [ ] `R3-WP04-A12` (L): 5 sesi nyata per CLI: ≥ 4 berstatus `MATCHED` atau `TOTAL_ONLY`. CLI yang tidak melaporkan usage dicatat `MISSING` dan tidak menggagalkan WP.

**Mundur:** pencatatan per turn bisa dimatikan; baris per dispatch tetap ditulis seperti sekarang.

# `R3-WP03` — Pindah provider di tengah task tanpa kehilangan konteks

* **Parent:** [Roadmap dan master spec R3](2026-12-07-release-3-5-roadmap-and-r3-spec.md) · **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md)
* **Status:** PROPOSED. Planner awal: Neon (2026-12-07). Revisi: Claude Opus 5.6 (2026-12-22).
* **Prasyarat:** `R3-WP01`, `R3-WP02`. **Membuka:** bagian handoff `R3-WP04`, `R5-WP02`.
* **Gate:** C + L + **IR**. **Lock:** `mcp-write-authority` (`handoff_store`), `backup` (tabel baru), `mpw-integration`.
* **Memperluas:** claim MPW yang sudah ada (`mpw-core/src/claims.rs`). Bukan lagi `MP-R2-WP04`, yang sudah pindah ke jalur MPW.

## 1. Hasil

Claude Code kena limit di tengah task. Gw pilih Codex, dan Codex melanjutkan dari kondisi terakhir tanpa gw menjelaskan ulang. Worker lama tidak bisa lagi mengubah task itu.

**Di luar scope:** menggabungkan branch otomatis, pindah provider tanpa persetujuan user, dan ringkasan bebas tanpa fakta git dan test.

## 2. Koreksi terhadap versi 7 Desember

| Rencana lama | Fakta | Keputusan |
| --- | --- | --- |
| Tambah `fencing_token: u64` per task | Sudah ada: `dispatches.fence` (naik terus) dan `DispatchId` acak | Pakai yang ada |
| Fence cukup untuk mencegah tulis basi | Fence hanya melindungi database MPW. Proses lama yang masih hidup tetap bisa mengubah **file** di worktree dan `git push` | Provider baru mulai **setelah** pohon proses lama terbukti mati (§3.2) |
| Fence naik monoton selamanya | `claims.sqlite3` adalah data runtime lokal. Kalau dihapus, hitungan mulai dari awal | Tambah `claim_store_id`; Mind Place membandingkan pasangan `(claim_store_id, fence)` |
| Heartbeat 15 s, TTL 60 s | Lease sekarang 15 menit; laptop yang sleep akan melewati 60 s | Lease tetap. Kematian proses dideteksi langsung, bukan dari lease habis |
| `verified_progress`, `next_actions`, `last_test_command` dipercaya | Isinya bisa ditulis model, jadi bisa berisi perintah titipan | Fakta dan klaim dipisah; perintah test hanya dari konfigurasi proyek |
| `ERR_STALE_FENCING_TOKEN` | MPW punya error `StaleDispatch` | Pakai yang ada |

## 3. Desain

### 3.1 Status

`HANDOFF_PENDING` adalah catatan pada dispatch, bukan status task baru, supaya transisi `status.rs` tetap.

```text
In Progress (dispatch A, fence 7)
   │ limit / pindah manual / crash
   ▼
stop diminta ─► pohon proses A mati ─► fakta diambil ─► paket disimpan ─► Ready
                    │ tidak mati dalam 10 s                                  │ claim
                    ▼                                                        ▼
              Blocked: "proses lama masih jalan"          In Progress (dispatch B, fence 8)
```

Handoff tidak bergantung pada Mind Place: kalau vault terkunci, paket disimpan di MPW dan dikirim nanti. Provider baru membaca salinan MPW.

### 3.2 Menghentikan worker lama

1. Tandai dispatch A berhenti; semua perintah `mpw` dari A mulai ditolak.
2. Hentikan seluruh pohon proses, bukan hanya proses utama. Di Windows, daemon memakai Job Object dengan kill-on-close lewat crate yang aman, karena workspace MPW melarang `unsafe`. Di kode sekarang, jalur headless memakai `Command::spawn` biasa dan belum punya pengurung pohon proses.
3. Pastikan mati dengan identitas PID + waktu mulai (`process.rs`).
4. Cabut kredensial MCP sesi A.
5. Baru buat fence berikutnya.

Kalau langkah 2 atau 3 gagal, task menjadi `Blocked`. Tidak ada opsi "lanjut saja" otomatis.

### 3.3 Isi paket

Dua bagian dengan tingkat kepercayaan berbeda:

```json
{
  "schema_version": "1",
  "handoff_id": "<uuid>",
  "task_key": "demo/task/greeting",
  "claim_store_id": "<uuid>", "dispatch_id": "dsp-…", "fence": 7,
  "stop_reason": "quota_exhausted",
  "facts": {
    "branch": "task/greeting", "head_sha": "…", "base_sha": "…",
    "dirty_files": [{"path": "src/a.rs", "sha256": "…"}], "dirty_truncated": false,
    "acceptance": [{"check_id": "c1", "status": "FAIL", "observed_at": "…"}],
    "prefix_hash": "sha256:…",
    "last_messages": [{"source_id": "…", "seq": 41}]
  },
  "claims": {
    "author": "claude-code", "progress": ["…"], "blockers": ["…"], "next": ["…"]
  }
}
```

- `facts` hanya diisi daemon dari git dan gate acceptance MPW. Runner tidak bisa mengisinya.
- `claims` boleh kosong. Saat stop mendadak memang kosong, dan paketnya tetap valid.
- `check_id` merujuk ke checklist yang dipin saat dispatch. Paket tidak pernah membawa teks perintah.
- Batas: 16 KiB per paket, 200 file, 10 butir per daftar, 300 karakter per butir. File berlebih ditandai `dirty_truncated`.
- Nama file dan pesan test disamarkan bila mengandung pola rahasia. Isi file tidak ikut; provider baru membacanya dari worktree.

### 3.4 Penyimpanan di Mind Place

Tabel `agent_handoffs`: hanya tambah, tidak ada update. `handoff_store` menerima paket jika:

- sesi asal ada dan milik klien bridge yang sama;
- untuk task dan `claim_store_id` yang sama, `fence` lebih besar dari yang terakhir; fence sama dan isi sama → receipt lama;
- `claim_store_id` baru diterima sebagai rantai baru dan store sebelumnya untuk task itu ditutup. Setelah ditutup, paket dari store lama ditolak.

`handoff_read` mengembalikan paket terakhir untuk task pada kredensial, dengan `facts` dan `claims` terpisah dan `claims` di dalam amplop data.

### 3.5 Saat provider baru mulai

Daemon membandingkan worktree dengan `facts` (HEAD dan hash file). Kalau beda, tampil "Worktree berubah sejak handoff" dan user memilih lanjut atau berhenti. Fakta terbaru yang masuk prompt, bukan yang lama.

## 4. Cara mengerjakan

| Langkah | Isi | Selesai jika |
| --- | --- | --- |
| 1 | Test yang membuktikan masalah: anak proses tetap menulis setelah dispatch dihentikan | test gagal di kode sekarang |
| 2 | Pengurung pohon proses dan urutan §3.2 | A01–A03 |
| 3 | `claim_store_id` di `claims.sqlite3` (skema v2, migrasi) | A04 |
| 4 | Pengambil fakta + paket lokal | A05–A07 |
| 5 | `handoff_store` / `handoff_read`, backup, forget | A08–A11 |
| 6 | CLI `mpw task handoff <task> --to <runner>` dan `inspect-handoff` | A12 |
| 7 | Uji nyata dua arah | A13–A15 |

## 5. Acceptance

**Tidak ada dua penulis**

- [ ] `R3-WP03-A01` (C + L): worker A membuat 3 lapis anak proses yang menulis file tiap 50 ms. Setelah handoff, 0 perubahan file dari A dalam 30 s, dan B baru mulai setelah semua anak mati.
- [ ] `R3-WP03-A02` (C): proses A yang menolak mati → task `Blocked`, B tidak pernah mulai.
- [ ] `R3-WP03-A03` (C): 1.000 balapan A dan B pada `checkpoint`, `done`, `ask`, dan `handoff` → hanya dispatch terkini yang berhasil; sisanya `StaleDispatch`, 0 perubahan state.
- [ ] `R3-WP03-A04` (C): `claims.sqlite3` dihapus lalu dibuat ulang → paket baru diterima sebagai rantai baru, paket dari store lama ditolak.

**Isi paket benar**

- [ ] `R3-WP03-A05` (C): 20 kondisi git (bersih, kotor, rename, hapus, detached, belum ada commit, nama Unicode, > 200 file) → `facts` sama dengan hasil git yang dihitung test secara terpisah.
- [ ] `R3-WP03-A06` (C): worker menulis `facts` palsu di output → tidak berpengaruh.
- [ ] `R3-WP03-A07` (C): stop mendadak tanpa panggilan model → paket valid dengan `claims` kosong.

**Keamanan**

- [ ] `R3-WP03-A08` (C): perintah di `claims`, nama file, dan pesan test tetap teks. Tidak ada proses yang dijalankan dari isi paket.
- [ ] `R3-WP03-A09` (C): kredensial sesi A setelah handoff ditolak di semua tool; kredensial B tidak bisa membaca task lain.
- [ ] `R3-WP03-A10` (C): canary rahasia di nama file dan error tidak ada di paket.
- [ ] `R3-WP03-A11` (C): paket ikut backup dan restore; forget sesi asal menghapus paket dan rujukannya.
- [ ] `R3-WP03-IR` (IR): `PASS` pada head SHA yang sama.

**Pengalaman dan performa** (`TARGET`, belum diukur)

- [ ] `R3-WP03-A12` (L): Mind Place terkunci saat handoff → B tetap bisa mulai dari salinan MPW, dan paket masuk Mind Place setelah dibuka.
- [ ] `R3-WP03-A13` (L): dari proses A mati sampai paket siap: p95 ≤ 500 ms pada repo uji 5.000 file. Waktu mematikan proses dilaporkan terpisah.
- [ ] `R3-WP03-A14` (L): Claude → Codex dan Codex → Claude, masing-masing 5 kali, pada task dengan test yang masih gagal: ≥ 4 dari 5 selesai tanpa user mengetik konteks. Semua kegagalan dilaporkan.
- [ ] `R3-WP03-A15` (L): dibanding melanjutkan tanpa paket (hanya worktree), jumlah tool call baca ulang turun. Angka dilaporkan; kalau tidak turun, nilai fitur ini ditinjau ulang sebelum rilis.

**Mundur:** matikan `handoff`. Task kembali ke alur `release` lalu `claim` seperti sekarang. Paket lama tetap terbaca.

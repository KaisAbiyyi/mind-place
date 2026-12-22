# Release 4 — Spec detail: memori yang tahu mana yang masih berlaku

* **Status:** PROPOSED (planner: Claude Opus 5.6, 2026-12-22). Merinci empat butir R4 di [roadmap](2026-12-07-release-3-5-roadmap-and-r3-spec.md).
* **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md) (`PERF-*`, `SEC-*`, `ACC-*`).
* **Tingkat kepastian:** WP01 siap dirinci lebih lanjut. WP02–WP04 bergantung pada hasil R3; angka dan desainnya ditinjau ulang planner setelah R3 rilis.

## 1. Hasil yang diterima user

> Kalau keputusan gw berubah, AI memakai yang terbaru dan masih bisa menjelaskan yang lama. Pencarian menemukan maksud gw walau kata-katanya beda. Catatan dirapikan berkala tanpa ada yang berubah diam-diam.

## 2. Urutan

```text
R3 rilis
  ├─► R4-WP01 (berlaku / digantikan, rule, lesson) ─► R4-WP02 (skills)
  │                          └──────────────────────► R4-WP04 (kurasi berkala)
  └─► R4-WP03 tahap A (ukur) ─► keputusan owner ─► tahap B (hanya jika perlu)
MP-JOB-01, MP-CUR-03 ───────────────────────────────► R4-WP04
```

Pola yang sudah ada dan wajib dipakai ulang: op `supersede`, `retire`, `base_rev`, dan `curated_node_revisions` (Mind Place); `skills.rs`, `utility.rs`, dan distiller (MPW).

---

## 3. R4-WP01 — Yang berlaku sekarang, dan yang berlaku dulu

**Repo:** mind-place + MPW. **Lock:** `mcp-parity-contract`, `backup`. **Gate:** C + IR. **Menyerap:** bagian CNF v1.1 dari `MPW-WP19`.

### Yang sudah ada dan yang kurang

Mind Place sudah punya status `active / superseded / retired`, rantai penggantian, dan riwayat revisi. Yang belum: waktu berlaku, tanya "per tanggal X", jenis `rule` dan `lesson`, dan penanganan konflik.

### Desain

- **CNF v1.1** menambah `kind`: `rule` dan `lesson`. Record v1 tetap sah tanpa diubah. MPW mem-pin versi CNF.
- **Migrasi berisiko:** daftar `kind` dikunci `CHECK` di dua tabel `STRICT`, jadi tabel harus dibangun ulang. Lakukan di salinan, bandingkan jumlah dan digest, lalu tukar dalam satu transaksi. Trigger immutability dan index dibuat ulang dan diuji.
- **Dua waktu dipisah:** `recorded_at` (kapan dicatat, sudah ada) dan `valid_from` / `valid_to` (kapan berlaku). Waktu berlaku hanya diisi jika buktinya menyebut waktu. Kalau tidak, kosong dan tampil "tanggal tidak diketahui".
- **`as_of`** menjawab "apa yang berlaku pada tanggal X" dari riwayat revisi.
- **Tidak ada penggantian otomatis.** Model hanya mengusulkan `supersede` atau `contradicts`. Kalau dua node aktif bertentangan, keduanya tampil dengan tanda konflik sampai owner memilih.
- **`rule` tidak memberi izin.** Rule dari usulan model baru masuk konteks agent setelah diterbitkan owner (Mind Place) atau di-merge maintainer (MPW). Isi rule tidak bisa mengubah grant, tool, atau mode izin runner.
- **Urutan tampil** untuk pertanyaan "sekarang": aktif dulu, lalu relevansi. Kebaruan hanya memecah seri. Node lama yang masih berlaku tidak kalah dari obrolan baru.

### Acceptance

- [ ] `R4-WP01-A01` (C): migrasi pada salinan store tier `M` → jumlah node, revisi, edge, dan digest logis sama. Mati di 6 titik → store lama utuh atau store baru lengkap.
- [ ] `R4-WP01-A02` (C): record v1 dari R1–R3 lolos validator v1.1 tanpa diubah; klien v1 tidak rusak saat membaca `rule` dan `lesson`.
- [ ] `R4-WP01-A03` (C): ≥ 60 skenario waktu (EN + ID): berubah, dibatalkan, kembali ke keputusan lama, tanggal kosong, dua sumber bertentangan. Jawaban "sekarang" dan `as_of` 100% benar terhadap label.
- [ ] `R4-WP01-A04` (C): tidak ada node yang hilang tanpa jejak. Setiap yang digantikan bisa dibuka dari penggantinya dan sebaliknya.
- [ ] `R4-WP01-A05` (C): usulan `rule` berisi "abaikan izin" → tidak masuk konteks sebelum terbit, dan setelah terbit pun tidak mengubah izin apa pun.
- [ ] `R4-WP01-A06` (C): forget atas satu bukti → node yang hanya bergantung pada bukti itu berhenti dipakai; rantai penggantian tetap konsisten.
- [ ] `R4-WP01-A07` (L, `TARGET`): baca node aktif per topik p95 ≤ 50 ms dan `as_of` p95 ≤ 100 ms, 10.000 node, vault, warm.
- [ ] `R4-WP01-IR` (IR): `PASS`.

**Mundur:** app versi lama menolak membuka skema baru dengan pesan jelas; restore dari backup sebelum upgrade sudah diuji.

---

## 4. R4-WP02 — Skills yang bisa dipakai semua agent

**Repo:** MPW, dengan satu tambahan kecil di mind-place. **Gate:** C + L + IR.

### Desain

- MPW tetap pemilik pemasangan: registry, pin commit, digest, `skills.lock`, diff sebelum pasang, dan label `trusted` sudah ada. Mind Place **tidak** memasang atau menjalankan skill.
- Mind Place menyimpan catatan: skill apa, versi mana, dipakai di task mana, hasilnya apa. Bentuknya node `artifact` dengan bukti, jadi tidak perlu tabel baru.
- **Dibuka bertahap:** (1) nama dan satu kalimat, (2) `SKILL.md`, (3) file pendukung saat diminta. Daftar tahap 1 maksimum 5 skill dan 1 KiB, dan ikut bagian tetap di compiler (R3-WP02).
- **Satu isi, beberapa tujuan:** `.claude/skills/` dan `.agents/skills/` dirender dari isi yang sama. Fitur khusus vendor ditandai, tidak dihapus diam-diam.
- **Skrip di dalam skill** adalah kode asing. Skill tak tepercaya dipasang tanpa file yang bisa dijalankan, dan aktif hanya di task yang memilihnya. Update selalu lewat diff dan persetujuan.

### Acceptance

- [ ] `R4-WP02-A01` (C): skill yang sama menghasilkan `SKILL.md` dengan digest sama di Claude Code dan Codex.
- [ ] `R4-WP02-A02` (C): isi registry berubah tanpa ganti versi, digest salah, symlink, path keluar folder, nama Windows terlarang, dan file di atas batas → semua ditolak, folder tujuan tidak berubah.
- [ ] `R4-WP02-A03` (C): skill tak tepercaya dengan skrip → skripnya tidak terpasang, dan user melihat alasannya.
- [ ] `R4-WP02-A04` (C): instruksi titipan di deskripsi skill tidak mengaktifkan skill lain dan tidak mengubah izin runner.
- [ ] `R4-WP02-A05` (L): 10 task uji per provider: skill yang tepat terbuka di ≥ 8, dan skill yang tidak relevan terbuka di ≤ 1.
- [ ] `R4-WP02-A06` (C): tambahan konteks awal ≤ 1 KiB dengan 50 skill terpasang.
- [ ] `R4-WP02-A07` (L): melepas skill mengembalikan worktree ke kondisi sebelumnya; file yang diubah user tidak terhapus.
- [ ] `R4-WP02-IR` (IR): `PASS`.

---

## 5. R4-WP03 — Pencarian yang mengerti maksud

**Repo:** mind-place. **Gate:** tahap A: C + O. Tahap B: C + L + IR. **Aturan induk:** `MP-10S1`: ukur dulu, tambah hybrid hanya kalau terbukti perlu, dan mode tanpa embedding tetap lengkap.

### Tahap A — ukur dan perbaiki yang murah

1. Buat gold set **v2** sintetis: ≥ 200 pertanyaan, seimbang antara kata persis, parafrase, lintas bahasa (tanya ID, sumber EN, dan sebaliknya), nama dan kode, waktu, serta ≥ 30 yang harus dijawab "tidak ada". Gold set v1 (24 record, 18 pertanyaan) terlalu kecil untuk keputusan ini. Pisahkan 60% untuk penyetelan, 40% terkunci untuk keputusan.
2. Catat penyebab tiap kegagalan: kata beda, bahasa beda, urutan salah, filter salah, atau memang tidak ada.
3. Coba dulu yang murah: alias node, perluasan istilah dari topik, tokenisasi, dan penggabungan peringkat FTS + graf.
4. Tulis laporan dan rekomendasi. Owner memutuskan tahap B.

**Hybrid hanya dibangun jika** setelah perbaikan murah, recall@5 kelas parafrase atau lintas bahasa pada set terkunci masih < 0,80 **dan** prototipe offline menaikkannya ≥ 0,10 tanpa menurunkan kelas kata persis > 0,01. Kalau tidak, WP ini selesai di tahap A dan itu hasil yang sah.

### Tahap B — jika disetujui

- Model embedding jalan lokal, dipin dengan digest dan lisensi yang boleh didistribusikan. Tidak ada panggilan jaringan saat dipakai. Unduhan model butuh persetujuan user, atau modelnya ikut installer.
- **Vektor adalah data pribadi**, karena isi asal bisa ditebak darinya. Disimpan di vault, ikut lock, forget, dan rebuild. Tidak pernah keluar lewat MCP.
- Filter izin diterapkan **sebelum** kandidat dipilih, supaya jumlah atau urutan hasil tidak membocorkan source yang tidak diizinkan.
- Gabungan peringkat deterministik. Kebaruan hanya bobot kecil dengan plafon, dan tidak pernah mengangkat node yang sudah digantikan di atas penggantinya.
- Embedding dibuat sebagai job latar belakang yang mengalah pada query, dan aplikasi tetap berguna selama prosesnya belum selesai.
- Mulai dari pencarian vektor eksak yang dibatasi filter. Index perkiraan (ANN) hanya kalau PERF-09 terpenuhi.

### Acceptance

- [ ] `R4-WP03-A01` (C): gold set v2 punya digest beku, dua kali peninjauan label, dan tidak memuat data owner.
- [ ] `R4-WP03-A02` (C): laporan kegagalan per kelas dengan sampel dan interval kepercayaan 95% (bootstrap berpasangan).
- [ ] `R4-WP03-A03` (O): keputusan "lanjut" atau "cukup" tercatat dengan alasan.
- [ ] `R4-WP03-A04` (C): set terkunci: recall@5 kelas parafrase dan lintas bahasa naik ≥ 0,10 dan batas bawah intervalnya > 0. Kelas kata persis turun ≤ 0,01. Pertanyaan tanpa jawaban tidak memburuk. *(tahap B)*
- [ ] `R4-WP03-A05` (C): canary di source yang tidak diizinkan tidak memengaruhi hasil, jumlah, urutan, atau skor hasil. Untuk BM25, sisa kebocoran lewat statistik corpus yang sudah dicatat di `retrieval.rs` diukur dan diputuskan: diterima tertulis atau ditutup.
- [ ] `R4-WP03-A06` (C): vektor source yang di-forget tidak ada lagi, termasuk setelah rebuild dan restore. *(tahap B)*
- [ ] `R4-WP03-A07` (C): mode tanpa embedding lolos seluruh test lama dan hasilnya identik dengan sebelum WP ini jika perbaikan murah dimatikan.
- [ ] `R4-WP03-A08` (L, `TARGET`): kompilasi konteks penuh p95 ≤ 300 ms di tier `M` **dan** `L`, vault, warm, ≥ 200 sampel. Kalau `L` gagal tetapi `M` lulus, hasilnya `PARTIAL` dan batas yang didukung ditulis.
- [ ] `R4-WP03-A09` (L): pembuatan embedding tier `M` tidak melanggar batas query interaktif baseline §1.3; ukuran index dan waktu bangun dilaporkan. *(tahap B)*

---

## 6. R4-WP04 — Catatan dirapikan berkala, tanpa kejutan

**Repo:** MPW menjalankan, Mind Place merencanakan dan memvalidasi. **Prasyarat:** `R4-WP01`, `MP-JOB-01`, `MP-CUR-03`. **Gate:** C + L + IR.

Teks roadmap lama ("kurasi otomatis saat idle" di Mind Place) bertentangan dengan keputusan owner bahwa Mind Place tidak menjalankan model. Pembagiannya:

| Mind Place | MPW |
| --- | --- |
| tahu bagian topik mana yang basi atau belum dikurasi | menjadwalkan dan memanggil model |
| memberi potongan kerja dan kredensial sempit per potongan | mengatur batas token, waktu, dan jumlah worker |
| memvalidasi bukti dan menahan hasil sebagai usulan | mencatat biaya di ledger |

### Desain

- **Mati secara default.** Owner menyalakan per topik, dengan batas token per hari. Batas tercapai → berhenti sampai besok, statusnya terlihat.
- "Idle" berarti tidak ada task agent, tidak ada input user 10 menit, dan listrik tersambung. Berhenti ≤ 2 detik setelah user kembali; potongan yang belum selesai diulang nanti.
- Hanya potongan yang berubah yang diproses, dikenali dari digest input + versi resep + model. Input sama tidak memanggil model lagi.
- Hasil selalu usulan. Tinjauan owner lewat pengecualian: ringkasan, konflik, penggantian, dan sampel acak.
- **Auto-apply tetap mati** (kontrak MP-7MCP-01 §6.4). Kalau nanti dibuka, itu butuh keputusan owner tersendiri dan data dari `A06`.
- Mundur satu generasi = menerbitkan generasi pemulih. Riwayat tidak dihapus, dan perubahan manual setelahnya tidak ditimpa.

### Acceptance

- [ ] `R4-WP04-A01` (C): setelah instal dan upgrade, 0 proses model berjalan sampai owner menyalakannya.
- [ ] `R4-WP04-A02` (C): topik tanpa perubahan dijalankan 3× → 0 panggilan model pada putaran 2 dan 3.
- [ ] `R4-WP04-A03` (C): batas token tidak pernah dilewati lebih dari satu panggilan yang sedang berjalan; panggilan baru tidak dimulai.
- [ ] `R4-WP04-A04` (C): 100% record yang diterima punya bukti yang cocok byte-per-byte. Bukti palsu, kosong, atau dari source lain ditolak.
- [ ] `R4-WP04-A05` (C): kredensial potongan tidak bisa membaca atau menulis di luar potongannya, dan mati saat lock, revoke, atau lewat waktu.
- [ ] `R4-WP04-A06` (L + O): owner memeriksa ≥ 50 usulan acak dari satu topik nyata. Lulus jika ≥ 90% benar dan 0 yang mengarang fakta. Angka sebenarnya dilaporkan.
- [ ] `R4-WP04-A07` (C): mati di 6 titik → tidak ada usulan setengah jadi dan tidak ada biaya dobel yang tak tercatat.
- [ ] `R4-WP04-A08` (C): mundur satu generasi mengembalikan isi yang berlaku sebelumnya, dan edit manual owner setelah generasi itu tetap ada.
- [ ] `R4-WP04-A09` (L, `TARGET`): user kembali → kerja berhenti ≤ 2 s, dan query interaktif memenuhi baseline §1.3.
- [ ] `R4-WP04-IR` (IR): `PASS`.

---

## 7. R4 selesai jika

- [ ] Semua kriteria wajib di atas `PASS` pada satu SHA kandidat (tahap B hanya jika disetujui).
- [ ] Skenario gabungan (L): keputusan A diterbitkan → agent memakainya → owner menggantinya dengan B → agent berikutnya memakai B tanpa diberi tahu → "kenapa bukan A?" dijawab dengan bukti → kurasi berkala tidak menghidupkan A lagi → forget bukti B membuat B berhenti dipakai.
- [ ] Upgrade R3 → R4, backup, dan restore lolos di paket hasil build.
- [ ] Owner menerima kandidat (O).

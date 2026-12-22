# Log sesi agent: mode A (dua aplikasi) dan mode B (satu aplikasi)

* **Status:** PROPOSED (planner: Claude Opus 5.6, 2026-12-22).
* **Keputusan owner 2026-12-22:** A selama MPW dan Mind Place masih terpisah. Begitu menjadi satu aplikasi, B wajib.
* **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md). **Dipakai oleh:** [`R3-WP01`](2026-12-07-r3-wp01-bridge-light-mcp-ingest.md).

## 1. Ringkasnya

| | Mode A | Mode B |
| --- | --- | --- |
| Berlaku saat | MPW dan Mind Place dua aplikasi | satu aplikasi |
| Bentuk log di disk | teks biasa, akses khusus akun owner | terenkripsi sejak byte pertama |
| Siapa bisa membaca saat vault terkunci | program di akun Windows yang sama | tidak ada, termasuk aplikasi itu sendiri |
| Dihapus | ≤ 24 jam setelah tersimpan di vault | segera setelah tersimpan di vault |
| Dikerjakan di | `R3-WP01` | paket penyatuan (§4) |
| Bisa dipilih user? | tidak, mengikuti bentuk aplikasi | tidak, dan tidak ada tombol kembali ke A |

"Satu aplikasi" berarti proses atau installer Mind Place yang menjalankan agent. Memasang tampilan MPW di jendela Mind Place saja, sementara agent tetap dijalankan daemon MPW terpisah, masih mode A.

## 2. Yang dibuat sekarang supaya B tidak menulis ulang

Interface `SessionSpool` di `mpw-core`, dengan operasi: `open`, `append`, `read_from(cursor)`, `mark_gap`, `ack`, `purge`, `usage`.

- Runner, cursor, gap, dan ingest hanya mengenal interface ini.
- `PlainSpool` (A) dibuat di R3. `SealedSpool` (B) dibuat di paket penyatuan.
- Satu suite uji berlaku untuk keduanya: urutan, mati mendadak, batas ukuran, gap, hapus.
- Cursor menyimpan nomor urut pesan, bukan posisi byte file, karena posisi byte berubah saat disegel.

## 3. Mode A

Rinciannya di `R3-WP01` §3.5 dan acceptance `R3-WP01-A02`, `A04`, `A10`, `A18`. Intinya: hapus ≤ 24 jam setelah tersimpan, batas 512 MiB per project, tidak ikut git, ukuran dan tombol hapus terlihat di UI. UI menyebut jujur bahwa log ini belum terenkripsi.

MPW yang dipakai tanpa Mind Place tidak pernah menerima tanda "tersimpan". Untuk itu log disimpan sampai user menghapus atau batas ukuran tercapai, dan UI mengatakannya.

## 4. Mode B

### 4.1 Prasyarat

1. **ADR penyatuan.** `AGENTS.md` dan kontrak keselarasan MPW hari ini melarang Mind Place menjalankan agent. ADR harus mengubah aturan itu dan menetapkan batas proses: bagian yang menjalankan agent tidak memegang kunci vault.
2. **`MP-SEC-13` `Done`.** Tanpa itu, segelnya bisa dibuka lewat DPAPI saja.
3. R3 rilis dengan `SessionSpool`.

### 4.2 Desain

```text
Vault terbuka  ─► buat pasangan kunci: privat disimpan DI DALAM vault, publik di memori
Agent bekerja  ─► tiap potongan disegel dengan kunci publik ─► disk (hanya ciphertext)
Vault terkunci ─► agent tetap bekerja, tidak ada yang bisa membaca balik
Vault dibuka   ─► buka segel ─► simpan ke arsip ─► hapus ciphertext
```

- **Kripto:** HPKE (RFC 9180), kunci isi baru per sesi, potongan ≤ 64 KiB dengan AEAD. ID sesi, nomor urut, dan versi ikut diautentikasi. Pustakanya dipilih di ADR dan ditinjau reviewer independen.
- **Kunci publik tidak dipercaya dari disk.** Kalau penyerang menukarnya, log akan tersegel untuk penyerang. Jadi kunci publik hanya diambil dari vault saat terbuka dan disimpan di memori. Setelah aplikasi baru dinyalakan, vault harus dibuka sekali sebelum agent bisa mulai.
- **Tulis berkala:** disegel tiap 64 KiB atau 1 detik. Mati mendadak bisa menghilangkan maksimal potongan terakhir, dan itu dicatat sebagai gap.
- **Saat terkunci:** agent tetap jalan, tampilan terminal ditutup, dan log tidak bisa dilihat sampai vault dibuka.
- **Rotasi:** pasangan kunci diganti tiap unlock. Kunci privat lama dihapus setelah antreannya kosong.

### 4.3 Salinan milik CLI agent

Claude Code, Codex, dan Antigravity menyimpan transcript sendiri dalam teks biasa. Tanpa ini ditangani, segel B hanya menutup satu dari dua salinan.

1. Agent dijalankan dengan profil terisolasi per aplikasi, seperti yang dirintis `MPW-WP25`, sehingga lokasi salinannya diketahui.
2. Setelah sesi tersimpan di vault, salinan di profil itu dihapus. Akibatnya fitur `resume` milik CLI hilang untuk sesi itu; penggantinya handoff dari `R3-WP03`.
3. Owner bisa menahan satu sesi supaya tetap bisa di-`resume`, dengan label "masih ada salinan tidak terenkripsi".
4. Profil CLI milik user di luar aplikasi **tidak pernah** disentuh.

Selama sesi berjalan, salinan milik CLI tetap teks biasa. UI dan dokumentasi tidak boleh menyebut sesi yang sedang berjalan "terenkripsi penuh". Kalau sebuah CLI tidak mendukung profil terisolasi, itu dicatat dan ditampilkan.

### 4.4 Pindah dari A ke B

1. Hentikan sesi baru. Tunggu atau hentikan sesi berjalan dengan persetujuan owner.
2. Buka vault, masukkan semua log A ke arsip, cocokkan jumlah dan hash.
3. Hapus log A. Pada SSD, penghapusan file tidak menjamin byte-nya hilang; layar migrasi mengatakannya.
4. Aktifkan B. Selama masih ada file log A, agent tidak bisa dijalankan.

Mati di langkah mana pun → lanjut dari langkah itu. Aplikasi satu tidak memuat `PlainSpool` sama sekali.

### 4.5 Cara mengerjakan

| Langkah | Isi | Selesai jika |
| --- | --- | --- |
| 1 | ADR penyatuan + pilihan pustaka HPKE | `INT-ADR-A01` |
| 2 | Uji cepat tiga CLI: profil terisolasi, lokasi transcript, efek hapus | tabel hasil per CLI dan versinya |
| 3 | `SealedSpool` + suite `SessionSpool` | `INT-LOG-A01`–`A04` |
| 4 | Migrasi A → B | `INT-LOG-A05` |
| 5 | Profil CLI dan retensi | `INT-LOG-A07` |
| 6 | UI saat terkunci, EN dan ID, gap protocol | ledger desain |
| 7 | Uji di perangkat owner | `INT-LOG-A08`–`A10` |

### 4.6 Acceptance

**Lock:** `crypto-migration`, `backup`, `mpw-integration`. **Gate:** C + L + O + IR.

- [ ] `INT-ADR-A01` (O + IR): ADR penyatuan `ACCEPTED`, `AGENTS.md` dan kontrak MPW diperbarui di PR yang sama.
- [ ] `INT-LOG-A01` (C): canary yang dicetak agent tidak ditemukan sebagai teks di folder mana pun milik aplikasi, saat berjalan, setelah selesai, dan setelah mati mendadak.
- [ ] `INT-LOG-A02` (C): dengan vault terkunci, seluruh file aplikasi + DPAPI akun yang sama tidak cukup untuk membuka log.
- [ ] `INT-LOG-A03` (C): potongan dihapus, ditukar, diulang, dipotong, atau dipindah ke sesi lain → terdeteksi, tidak pernah masuk arsip sebagai isi sah. Kunci publik yang ditanam di disk tidak pernah dipakai.
- [ ] `INT-LOG-A04` (C): proses dimatikan di 8 titik yang sama dengan `R3-WP01-A02` → kehilangan maksimal satu potongan terakhir, tercatat sebagai gap, 0 duplikat.
- [ ] `INT-LOG-A05` (C + L): migrasi dari antrean A berisi 100 sesi, dimatikan di tiap langkah → semua sesi ada di arsip, 0 file log A tersisa, dan B tidak aktif sebelum itu benar.
- [ ] `INT-LOG-A06` (C): paket satu aplikasi tidak memuat `PlainSpool`; tidak ada setting, env, atau argumen yang mengaktifkan log teks biasa.
- [ ] `INT-LOG-A07` (L): untuk tiap CLI, salinan di profil terisolasi hilang setelah sesi tersimpan, dan profil pribadi user tidak berubah satu byte pun.
- [ ] `INT-LOG-A08` (L): vault dikunci saat 3 agent bekerja, dibuka 30 menit kemudian → semua sesi lengkap di arsip, antrean kosong ≤ 60 detik.
- [ ] `INT-LOG-A09` (L): tambahan waktu di jalur output runner p95 ≤ 5 ms per baris dan throughput turun ≤ 5% dibanding mode A (`TARGET`, belum diukur).
- [ ] `INT-LOG-A10` (C + L): backup, restore, ganti password, dan recovery saat antrean berisi → tidak ada sesi tersegel yang menjadi tidak bisa dibuka tanpa peringatan sebelumnya.
- [ ] `INT-LOG-IR` (IR): `PASS` pada head SHA yang sama.

**Bukan janji mode B:** malware yang berjalan saat vault terbuka, isi memori dan pagefile, salinan CLI selama sesi berjalan, dan data yang sudah dikirim ke vendor AI.

## 5. Kapan

Penyatuan aplikasi belum punya release. Paling cepat setelah R3 (`v1.1.0`), karena butuh `SessionSpool` dan `MP-SEC-13`. Owner memilih release-nya saat ADR penyatuan dibuat. Rilis pertama yang menyatukan kedua aplikasi **tertahan** sampai semua acceptance §4.6 lulus.

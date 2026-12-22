# Gerbang kepercayaan: syarat "Trust & Continuity" dan cara memenuhinya

* **Status:** PROPOSED (planner: Claude Opus 5.6, 2026-12-22).
* **Sumber syarat:** `docs/MAIN-PLAN.md` §3 dan §4. Dokumen ini tidak mengubah scope, prasyarat, lock, atau gate di sana. Yang ditambah hanya urutan, cara mengerjakan, dan acceptance.
* **Nomor versi (owner, 2026-12-22):** nomor rilis mengikuti [roadmap §7](2026-12-07-release-3-5-roadmap-and-r3-spec.md), `v1.0.0` menunggu G1 di §3. "Trust & Continuity" penuh (G0–G3) adalah tonggak terpisah.
* **Sumber status:** Notion *Mind Place · Execution Tasks*, dibaca 2026-12-22. Status akan berubah; Notion yang benar.
* **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md) (`PERF-*`, `SEC-*`, `ACC-*`). Masalah terbuka: [daftar issue](2026-12-22-issue-register.md).

## 1. Arti tonggak ini

MAIN-PLAN §3 mendefinisikan "Trust & Continuity": data terenkripsi, bisa dipulihkan, dikurasi dengan bukti, dan bisa dibaca serta ditulis dari Claude, ChatGPT, dan Gemini. Syarat keluarnya empat:

1. semua task di MAIN-PLAN §4.2 diterima;
2. Parity Matrix terisi untuk ketiga provider (`DEFERRED` atau `PROVIDER_BLOCKED` boleh, asal tercatat jujur);
3. kandidat rilis `MP-10E` jadi;
4. uji akhir `MP-10L1`–`L3` dan `MP-10U1`–`U2` lulus.

**Kondisi hari ini: belum satu pun dari keempatnya terpenuhi.** R1 dan R2 menutup sebagian besar syarat "dikurasi dan bisa dibaca". Yang belum punya jadwal adalah bagian **kepercayaan**: kunci, hapus, pulih, dan bukti rilis.

## 2. Syarat yang mana

### 2.1 Sisa "Continuity Preview" (harus beres dulu)

| Task | Status Notion | Yang kurang | Siapa |
| --- | --- | --- | --- |
| `MP-GOV-04` proteksi `main` | Owner Gate | GitHub hari ini: `protected=false`, 0 ruleset | **owner** |
| `MP-GOV-03` batas AI review | Owner Gate | keputusan owner atas PR #140 | **owner** |
| `MP-SEC-10` helper tunnel mati bersama app | Review | terima hasil uji Windows, tutup issue #110 | reviewer |
| `MP-DOC-01` rapikan status | Claimed | banyak status basi, lihat §2.4 | agent |
| `MP-UI-L1`, `MP-UI-U1` uji UI asli | Ready, Blocked | belum dijalankan | lokal + owner |

`MP-9C`, `MP-9E`, dan `MP-7MCP-02` sudah `Done`.

### 2.2 Syarat yang ditutup R1 dan R2

Tidak perlu rencana baru. Begitu paketnya diterima, task lama ditutup dengan tautan ke paket itu.

| Syarat | Ditutup oleh | Sisa sesudahnya |
| --- | --- | --- |
| `MP-TOP-01` topik | `MP-R1-WP03` (Done) | tinggal menutup status |
| `MP-CUR-01`, `02`, `03` | `MP-R1-WP03`, `WP04` | cek sinyal cakupan di jawaban cloud |
| `MP-CUR-04` agent kit | `MP-R1-WP06` | varian Codex |
| `MP-NET-01`, `02` | `MP-R1-WP08` | — |
| `MP-NET-03` | `MP-R1-WP09` (baca), `MP-R2-WP02` (tulis) | ChatGPT lewat URL universal |
| `MP-7MCP-06` baca Gemini | `MP-R1-WP02`, `WP09` | — |
| `MP-7MCP-05` tulis cloud | `MP-R2-WP01` | — |
| `MP-7MCP-03` tulis lokal | sebagian oleh `MP-R1-WP05` | klien lokal selain Claude Code dan Antigravity |
| `MP-PAR-02` Parity Matrix | sebagian oleh `WP02`, `WP09`, `MP-R2-WP02` | sel ChatGPT dan sel klien lokal lain |
| `MP-UX-06` tinjauan kurasi | sebagian oleh `MP-R1-WP07` | sampel acak dan bilah cakupan |

### 2.3 Syarat yang belum punya jadwal

| Kelompok | Task | Status Notion | Keadaan yang gw cek di kode (`integration/r1-curation`) |
| --- | --- | --- | --- |
| **Kunci** | `MP-SEC-13` | Ready | password dicek sebagai verifier, lalu kunci vault dibuka lewat DPAPI. Password **tidak** ikut membungkus kunci. Auto-lock saat idle atau layar terkunci tidak ditemukan |
| **Hapus** | `MP-9C2` | Ready | forget masih logis; kode sendiri menyatakan belum boleh mengklaim terhapus fisik |
| **Hapus × pulih** | `MP-9C3` | Ready | tanda hapus ada di dalam `state.sqlite3`, jadi backup lama tidak memilikinya |
| **Pindah dan pulih** | `MP-9F`, `MP-10D` | Ready, Backlog | — |
| **Peta ancaman** | `MP-SEC-15` | Ready | — |
| **Bukti rilis** | `MP-CI-QUAL-01`, `MP-REL-01` | Ready | tidak ada gerbang p95 di workflow atau script |
| **Job latar** | `MP-JOB-01`, `MP-11D` | Ready, Blocked | — |
| **Bukti riwayat** | `MP-11B1` | Ready | — |
| **Saringan rahasia** | `MP-11C` | Blocked (menunggu JOB-01) | versi ringan sudah dipakai di `MP-R1-WP09` |
| **Lanjut kerja** | `MP-11A` Resume Pack | Blocked | — |
| **ChatGPT baca** | `MP-7MCP-04` | Ready | — |
| **UI** | `MP-UX-01`–`05`, `07` | Blocked, Backlog | — |
| **Uji dan rilis** | `MP-9L1/L2/U1/U2`, `MP-10E`, `MP-10L1`–`L3`, `MP-10U1/U2` | Backlog | — |

`MP-SEC-11`, `MP-SEC-12`, `MP-7MCP-01`, dan `MP-PAR-01` sudah `Done`. Sisa `MP-SEC-12` ada di daftar issue.

### 2.4 Status yang harus dirapikan dulu

Tanpa ini, daftar di atas terlihat lebih panjang daripada kenyataannya. Masuk `MP-DOC-01`:

- `MP-TOP-01` masih `Ready` walau `MP-R1-WP03` sudah `Done`.
- `MP-CUR-*`, `MP-NET-*`, dan `MP-7MCP-05` perlu catatan "ditutup oleh paket R1/R2".
- `MPW-WP12`, `WP16`, dan `WP21` belum `Done` di Notion, padahal issue GitHub-nya sudah ditutup.
- Issue #126, #149, dan #150 masih terbuka padahal `MP-9B`, `MP-9E`, dan `MP-9D` sudah `Done`.

- [ ] `TRUST-DOC-A01`: setiap task di MAIN-PLAN §4.2 punya tepat satu dari: `Done` + SHA, "ditutup oleh paket X", atau masuk gelombang di §3.

---

## 3. Urutan: empat gelombang

```text
Sekarang, paralel dengan R1/R2 (tidak menyentuh kode yang sama)
  G0  GOV-04 · GOV-03 · REL-01 (pesan sertifikat) · MP-SEC-15 · DOC-01 · terima MP-SEC-10

Setelah R1 rilis, selesai sebelum R3 mulai = GERBANG R3 = v1.0.0
  G1  CI-QUAL-01 ─► MP-SEC-13 ─► 9C3

Boleh berjalan bersama R3
  G2  JOB-01 ─► 11C, 11D      9C2 (setelah 9C3)      9F ─► 10D
      11B1                    11A                    7MCP-04

Setelah G2
  G3  UX-01..05, 07 · sisa PAR-02, CUR-04, 7MCP-03 · 9L1/L2/U1/U2
      └─► 10E ─► 10L1..L3 ─► 10U1/U2 ─► tonggak tercapai
```

Alasan urutan:

- **`CI-QUAL-01` paling awal di G1**, supaya `MP-SEC-13` dan `9C3` langsung diuji dengan gerbang yang benar.
- **`MP-SEC-13` sebelum `9C3`**: keduanya mengubah isi backup dan recovery kit. Formatnya cukup berubah sekali.
- **`9C2` setelah `9C3`**: menghapus fisik tidak ada gunanya kalau backup lama bisa mengembalikannya.
- **`REL-01` dipesan sekarang** karena waktu tunggunya di luar kendali kita.
- G1 satu per satu; ketiganya menyentuh kunci, backup, atau CI. Di G2, task dengan lock berbeda boleh paralel.

**Hubungan dengan nomor rilis.** `v1.0.0` keluar saat G1 selesai, jadi password sudah mengunci kunci data. Sebelum itu semua rilis, termasuk R2, memakai `0.9.x`. Catatan rilis `0.9.x` wajib menyebut bahwa password belum mengunci kunci data dan backup lama bisa mengembalikan data terhapus. Catatan rilis `v1.0.0` menyebut yang masih tersisa dari G2 dan G3, misalnya hapus belum fisik.

- [ ] `TRUST-V1-A01` (O): `v1.0.0` hanya diberikan pada SHA yang memuat `MP-SEC-13` dan `MP-9C3` dengan semua acceptance `PASS`, serta `MP-SEC-15` dan `MP-CI-QUAL-01` `Done`.
- [ ] `TRUST-NOTE-A01` (O): catatan rilis dan layar Keamanan tidak mengklaim satu pun hal di §2.3 yang belum `Done`.

---

## 4. Gelombang 0

### `MP-GOV-04` — proteksi `main` (owner)

Ikuti runbook `docs/governance/OWNER-MANUAL-MERGE-RUNBOOK.md`. Aturan minimum: wajib PR, force-push dan hapus branch ditolak, cek CI wajib, daftar bypass kosong, auto-merge mati. Aturan "wajib 1 approval" jangan dinyalakan dulu: owner adalah satu-satunya kontributor dan GitHub tidak mengizinkan menyetujui PR sendiri, jadi semua merge akan macet.

- [ ] `TRUST-GOV04-A01` (O): pembacaan API menunjukkan `protected=true` dan isi ruleset sama dengan runbook.
- [ ] `TRUST-GOV04-A02` (O): push langsung ke `main` dan force-push ditolak pada percobaan nyata; PR dengan cek merah tidak bisa di-merge.

### `MP-REL-01` — tanda tangan rilis (owner + cloud)

1. Owner memilih jalur sertifikat dan memulai verifikasi identitas. Kunci pribadi tidak pernah masuk repo, log, atau chat.
2. Cloud menyiapkan workflow: SHA-256, build attestation, SBOM. Bagian ini tidak menunggu sertifikat.

- [ ] `TRUST-REL01-A01` (O): sertifikat aktif, cara simpan kunci dan rencana jika bocor tertulis.
- [ ] `TRUST-REL01-A02` (C): paket hasil CI punya SHA-256, SBOM, dan attestation yang lolos verifikasi; paket yang diubah 1 byte gagal.
- [ ] `TRUST-REL01-A03` (L): Windows menampilkan nama penerbit yang benar pada installer.

### `MP-SEC-15` — satu threat model

Mulai dari aset dan lawan di baseline §2.1. Tiap klaim punya kolom: lawan, janji, **bukan janji**, dan nama test. Contoh bukan janji: malware yang berjalan saat vault terbuka tetap bisa membaca layar dan memori.

- [ ] `TRUST-SEC15-A01` (C): setiap klaim keamanan di README dan UI menunjuk ke satu baris threat model; tiap baris menunjuk test yang ada atau `GAP` dengan ID task.
- [ ] `TRUST-SEC15-A02` (C): script CI gagal jika baris menunjuk test yang tidak ada.

---

## 5. Gelombang 1: gerbang R3

### `MP-CI-QUAL-01` — uji per SHA dan gerbang p95

1. Workflow manual menerima SHA penuh, bukan nama branch, dan menulis receipt untuk SHA itu.
2. Matrix penuh tiap malam di `main`; hasil gagal membuka satu catatan, bukan satu per malam.
3. Gerbang performa memakai PERF-05 dan PERF-08: base dan head di job yang sama, bergantian.

- [ ] `TRUST-CIQ-A01` (C): SHA yang sama dari PR, branch, dan manual menghasilkan receipt dengan SHA dan daftar cek yang sama.
- [ ] `TRUST-CIQ-A02` (C): perlambatan sintetis 1,5× pada satu query membuat gerbang gagal; 10 run base lawan base tidak pernah gagal.
- [ ] `TRUST-CIQ-A03` (C): job yang dilewati tampil `NOT_RUN`, tidak pernah hijau.

### `MP-SEC-13` — password benar-benar mengunci data

**Masalahnya sekarang.** Password hanya pintu di aplikasi. Kunci data dibuka oleh Windows (DPAPI). Program lain yang berjalan di akun Windows yang sama secara prinsip bisa meminta Windows membukanya tanpa tahu password.

**Desain**

1. Kunci pembungkus `K_pw` = Argon2id(password, salt acak). Parameter awal sama dengan hari ini (64 MiB, 3 iterasi) dan disimpan di manifest dengan batas bawah yang tidak bisa diturunkan.
2. Kunci vault dibungkus `K_pw` lewat AES-256-GCM, lalu hasilnya dibungkus lagi DPAPI. Jadi perlu **password dan akun Windows**. Identitas vault dan versi format ikut diautentikasi.
3. Recovery code tetap jalur terpisah dan tidak berubah.
4. Verifier password lama dihapus setelah migrasi. Berhasil membuka bungkus = password benar. Unlock tetap menjalankan Argon2 satu kali, bukan dua.
5. Migrasi hanya membungkus ulang kunci; data tidak dienkripsi ulang. Urutan: tulis manifest baru di file sementara → flush → buka lagi dengan password → ganti secara atomik.
6. **Backup.** Backup sekarang menyalin manifest vault, termasuk bungkus DPAPI. Backup baru tidak lagi membawa bungkus DPAPI-saja. Untuk backup lama, app menampilkan daftarnya dan menawarkan membuat pengganti; app tidak menghapus backup sendiri.
7. Auto-lock: idle, sleep, dan layar terkunci.

**Keputusan yang muncul di sini.** Auto-lock menutup gateway, jadi claude.ai di HP tidak bisa menjangkau Mind Place saat PC terkunci. Usulan: default semuanya terkunci. Ada pilihan eksplisit "Tetap terhubung sampai jam …" (maksimum 12 jam, selalu terlihat, sleep tetap mengunci) yang mengunci layar aplikasi tetapi membiarkan gateway hidup. Pilihan ini harus ditulis di ADR `MP-SEC-13`.

**Acceptance** — lock `crypto-migration`, gate C + L + IR

- [ ] `TRUST-SEC13-A01` (C): tanpa password, manifest + DPAPI di akun yang sama **tidak** dapat membuka vault. Test memanggil jalur kripto langsung, bukan lewat UI.
- [ ] `TRUST-SEC13-A02` (C): proses dimatikan di setiap langkah migrasi → vault selalu terbuka dengan password lama atau baru yang benar, dan recovery code selalu bekerja.
- [ ] `TRUST-SEC13-A03` (C): parameter Argon2 yang diturunkan, salt yang ditukar, manifest dari vault lain, atau byte yang diubah → ditolak.
- [ ] `TRUST-SEC13-A04` (C): ganti password tidak mengubah satu byte pun data; bungkus lama tidak tersisa di folder vault.
- [ ] `TRUST-SEC13-A05` (C): backup baru tidak memuat bungkus DPAPI-saja, dan restore dengan recovery code tetap lulus.
- [ ] `TRUST-SEC13-A06` (L): idle, sleep, dan Win+L mengunci dalam ≤ 5 detik; listener tertutup dan kunci di memori dihapus lewat jalur `zeroize` yang ada.
- [ ] `TRUST-SEC13-A07` (L): waktu unlock di perangkat owner p95 ≤ 2 detik (`TARGET`, belum diukur) dan tidak lebih lambat dari 1,2× sebelum perubahan.
- [ ] `TRUST-SEC13-A08` (IR): `PASS` pada head SHA, tanpa P0/P1 terbuka.

**Mundur:** app lama menolak manifest baru dengan pesan jelas. Kembali ke versi lama hanya lewat backup + recovery code.

### `MP-9C3` — yang dihapus tidak hidup lagi dari backup

**Desain**

1. Buku hapus terpisah dari database: hanya bisa ditambah, tiap baris memuat hash baris sebelumnya. Isinya ID yang di-HMAC dengan kunci turunan vault, jenis, dan waktu. Tidak ada judul atau teks.
2. Urutan forget: tulis buku hapus dan flush → jalankan forget di database → catat selesai. Kalau mati di tengah, startup menyelesaikan.
3. Setiap backup baru dan recovery kit membawa salinan buku hapus.
4. Restore menggabungkan buku dari backup dengan buku terbaru yang ditemukan, menerapkan semuanya di folder sementara, memverifikasi, **baru** mengaktifkan vault.
5. Buku yang rantainya putus, atau lebih pendek dari yang pernah dicatat vault, menghentikan restore dan meminta keputusan owner.

**Bukan janji:** kalau satu-satunya salinan yang tersisa adalah backup lama, app tidak bisa tahu ada yang pernah dihapus sesudahnya. UI harus mengatakannya saat restore. Penjangkaran luar ada di `MP-11B2`.

**Acceptance** — lock `backup`, gate C + IR

- [ ] `TRUST-9C3-A01` (C): backup → forget → restore backup itu dengan buku terbaru: canary tidak ditemukan di arsip, index, Memory, graph, MCP, dan export.
- [ ] `TRUST-9C3-A02` (C): proses mati di setiap titik forget dan restore → tidak pernah ada vault aktif yang memuat data terhapus.
- [ ] `TRUST-9C3-A03` (C): baris dihapus, ditukar, diubah, atau buku dipotong → terdeteksi, restore berhenti.
- [ ] `TRUST-9C3-A04` (C): buku tidak memuat ID mentah, judul, atau teks (cari canary).
- [ ] `TRUST-9C3-A05` (C): restore dengan 10 ribu entri buku menambah ≤ 10% waktu restore tier `M` (`TARGET`, belum diukur).
- [ ] `TRUST-9C3-A06` (C): restore tanpa buku terbaru menampilkan peringatan EN dan ID; tidak pernah menyatakan "semua penghapusan diterapkan".
- [ ] `TRUST-9C3-A07` (IR): `PASS` pada head SHA.

---

## 6. Gelombang 2

Tiap task mendapat brief sendiri sebelum diambil. Tabel ini menetapkan pendekatan dan acceptance minimum yang tidak boleh dikurangi oleh brief.

| Task | Cara mencapai | Acceptance minimum |
| --- | --- | --- |
| `MP-9C2` hapus fisik | kunci per objek dibungkus kunci vault; hapus = musnahkan kunci lalu ciphertext; objek yang dipakai bersama dihitung rujukannya | `TRUST-9C2-A01`: setelah forget, ciphertext yang dipulihkan dari disk tidak dapat dibuka dengan kunci vault. `A02`: objek yang masih dipakai sumber lain tetap utuh. `A03`: mati di tiap langkah → selesai saat startup. `A04`: tanda terima menyebut backup mana yang masih memuat data. IR |
| `MP-9F` pindah dan migrasi | satu format ekspor berversi; impor ke vault baru; index selalu dibangun ulang | `TRUST-9F-A01`: ekspor → impor di mesin lain → digest logis sama, jumlah node, bukti, dan topik sama. `A02`: tiap versi skema yang pernah dirilis bisa naik ke versi terbaru dari fixture. `A03`: ekspor tidak memuat data yang sudah di-forget |
| `MP-10D` uji gangguan | satu harness untuk mati mendadak, disk penuh, file terkunci antivirus, dan byte rusak | `TRUST-10D-A01`: ≥ 500 percobaan per jalur (tulis, impor, backup, restore, migrasi) dengan seed tercatat → 0 kehilangan data yang sudah dinyatakan tersimpan. `A02`: byte rusak selalu terdeteksi, tidak pernah tampil sebagai isi |
| `MP-JOB-01` job latar | tabel job + checkpoint; pekerja berhenti memberi jalan pada query; berhenti saat lock | `TRUST-JOB-A01`: mati di titik acak → lanjut tanpa dobel atau hilang. `A02`: query interaktif memenuhi baseline §1.3 saat job berjalan. `A03`: lock menghentikan job ≤ 2 detik, dan job lanjut hanya setelah unlock |
| `MP-11D` impor riwayat besar | memakai JOB-01; tiap batch langsung bisa dicari | `TRUST-11D-A01`: impor tier `L` bisa dijeda, dilanjut, dibatalkan. `A02`: batch pertama bisa dicari sebelum impor selesai. `A03`: memori puncak tercatat dan punya plafon |
| `MP-11C` Secret Shield | satu jalur saringan untuk semua keluaran; deteksi lokal; penanda stabil; cloud selalu disamarkan | `TRUST-11C-A01`: setiap jalur keluar cloud melewati saringan (uji daftar tool, bukan sampel). `A02`: recall dan precision per jenis rahasia dilaporkan pada set uji sintetis; pola kunci provider yang dikenal 100%. `A03`: tambahan waktu p95 ≤ 10 ms per jawaban 16 KiB (`TARGET`). IR |
| `MP-11B1` riwayat terverifikasi | catatan berantai berisi komitmen ber-salt; checkpoint ditandatangani kunci perangkat; tool `memory_verify` | `TRUST-11B1-A01`: ubah, hapus, sisipkan, atau tukar satu baris → terdeteksi dengan posisi. `A02`: catatan tidak memuat teks atau hash tanpa salt. `A03`: forget tetap bisa berjalan tanpa merusak rantai. IR |
| `MP-11A` Resume Pack | dibangun dari node terbit per topik, muat dalam batas klien, urutan byte stabil | `TRUST-11A-A01`: tiap kalimat fakta punya bukti. `A02`: input sama → byte sama. `A03`: tidak memuat usulan yang belum terbit atau data terhapus. Dipakai ulang oleh R3-WP02, jangan dibuat dua kali |
| `MP-7MCP-04` ChatGPT baca | kontrak dan katalog cloud yang sama, tanpa cabang nama provider | `TRUST-GPT-A01`: suite MP-PAR-01 lulus. `A02`: hasil klien asli dicatat di Parity Matrix; kalau paket akun memblokir, `PROVIDER_BLOCKED` |

---

## 7. Gelombang 3: UI, uji akhir, rilis

1. **UI (`MP-UX-01`–`05`, `07`).** Banyak yang sudah berubah lewat `MP-UI2`. Langkah pertama adalah membandingkan tiap task dengan UI sekarang, lalu hanya mengerjakan selisihnya. Ikuti gap protocol, EN dan ID bersama. `MP-UX-02` (siapa yang bisa membaca saat ini) dan `MP-UX-05` (recovery code) paling penting karena menyangkut kepercayaan.
2. **Tutup sel Parity Matrix** untuk klien lokal lain, ChatGPT, dan varian agent kit Codex.
3. **`MP-9L1`, `9L2`, `9U1`, `9U2`** pada build yang memuat `MP-SEC-13` dan `9C2`.
4. **`MP-10E`**: bekukan satu SHA, bangun sekali, tanda tangani, jalankan seluruh gerbang.
5. **`MP-10L1`–`L3`, `MP-10U1`–`U2`** pada paket yang persis sama. Bug yang ditemukan = SHA baru dan ulang dari langkah 4.

- [ ] `TRUST-REL-A01` (C): semua prasyarat `MP-10E` `Done` dengan SHA yang merupakan leluhur SHA kandidat.
- [ ] `TRUST-REL-A02` (C): semua required check **berjalan** dan hijau di SHA kandidat, termasuk 100K dan gerbang p95.
- [ ] `TRUST-REL-A03` (L): naik versi dari R1, R2, dan rilis terakhir pada salinan vault uji: jumlah sumber, digest arsip, node terbit, dan daftar hapus sama.
- [ ] `TRUST-REL-A04` (L): skenario bencana: folder vault hilang → pulih di akun Windows lain dengan backup + recovery code, tanpa bantuan developer.
- [ ] `TRUST-REL-A05` (O): tidak ada issue P0/P1 terbuka di daftar issue; P2 yang tersisa ditulis di catatan rilis.
- [ ] `TRUST-REL-A06` (O): owner menerima `MP-10U1` dan `MP-10U2`, lalu menyatakan tonggak "Trust & Continuity" tercapai pada rilis itu.

## 8. Yang hanya bisa dilakukan owner

| Kapan | Aksi | Task |
| --- | --- | --- |
| sekarang | nyalakan proteksi `main` | `MP-GOV-04` |
| sekarang | pilih dan pesan sertifikat code signing | `MP-REL-01` |
| sekarang | putuskan lisensi yang ditolak kebijakan | issue #181 |
| sebelum G1 | putuskan perilaku auto-lock dan "Tetap terhubung" | `MP-SEC-13` |
| sebelum G1 | putuskan nasib backup lama yang masih memakai bungkus DPAPI | `MP-SEC-13` |
| G3 | uji akhir dan nomor versi | `MP-10U1`, `MP-10U2` |

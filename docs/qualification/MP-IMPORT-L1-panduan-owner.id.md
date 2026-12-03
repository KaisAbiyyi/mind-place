# Panduan L1 untuk Owner: Uji Impor Ekspor Asli (`MP-IMPORT-L1` / `MP-R1-WP01`)

Panduan ini disiapkan agar kamu bisa menjalankan uji kualifikasi lokal **L1** sendiri di **Windows x64** pada **ekspor asli** (ChatGPT, Gemini, dan Claude) ke arsip sementara yang terpisah.

- **Status saat dokumen ini dibuat:** `NOT_RUN` (belum ada laporan ekspor asli dari owner).
- **Aturan privasi & kunci vault:** Agen tidak pernah menjalankan L1 pada ekspor asli, tidak pernah membaca berkas ekspor asli, dan tidak pernah meminta atau menyimpan PIN/kunci vault. Saat menguji UI app, **kamu sendiri yang mengetik PIN langsung di app**.
- **Template bukti:** Setelah selesai, salin dan isi hanya [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md) tanpa isi obrolan, judul, email, atau nama file yang memuat identitas.

---

## Ringkasan Peta Langkah

- [ ] **Langkah 1:** Cek SHA cabang dan alat di PowerShell
- [ ] **Langkah 2:** Unduh ekspor asli dari ChatGPT, Gemini, dan Claude.ai
- [ ] **Langkah 3:** Siapkan folder kerja di luar repo (bukan OneDrive) dan folder run kosong
- [ ] **Langkah 4:** Build harness mode vault terenkripsi
- [ ] **Langkah 5:** Jalankan harness mode vault untuk **ChatGPT** (`.zip`)
- [ ] **Langkah 6:** Jalankan harness mode vault untuk **Gemini Takeout** (`.zip`)
- [ ] **Langkah 7:** Jalankan harness mode vault untuk **Claude.ai** (`.zip` / split parts)
- [ ] **Langkah 8:** Ulangi 1 provider dengan **folder hasil ekstrak** (+ opsional mode plaintext lama)
- [ ] **Langkah 9:** Pahami arti keluaran dan apa yang dilakukan jika gagal
- [ ] **Langkah 10:** Uji terpisah lewat **UI App** (Import dialog, kunci vault, otorisasi kedaluwarsa, lanjut ulang)
- [ ] **Langkah 11:** Hapus folder sementara dan kirim template bukti terisi

---

## Langkah 1 · Cek SHA, Kebersihan Repo, dan Alat

Pastikan kamu berada di root checkout repo pada commit/PR yang mau diuji, lalu buka **PowerShell** di folder repo tersebut.

- [ ] Catat exact SHA yang diuji:

```powershell
git rev-parse HEAD
```

- [ ] Pastikan checkout bersih (jangan menguji sambil ada perubahan lokal yang belum jelas):

```powershell
git status
```

- [ ] Catat versi Windows dan pastikan `cargo`, `rustc`, dan `node` tersedia:

```powershell
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, OSArchitecture
```

```powershell
rustc --version
```

```powershell
node --version
```

> **Jika `rustc` / `cargo` tidak dikenali di jendela PowerShell itu**, jalankan baris berikut agar folder `.cargo\bin` aktif di jendela saat ini:

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
```

- [ ] **Catatan Antivirus (AV):** Jangan mematikan AV secara umum. Biarkan AV aktif seperti biasa. Hanya jika sebuah run gagal dengan error berkas terkunci (*sharing violation* / `EBUSY`), kamu boleh menjeda pemindaian real-time khusus pada folder kerja L1 (`D:\mp-import-l1\`) lalu mencatatnya di template bukti.

---

## Langkah 2 · Minta & Unduh Ekspor Asli

Unduh ekspor terbaru. **Jangan edit, jangan buka lalu zip ulang**, dan jangan ubah struktur di dalam `.zip`.

- [ ] **ChatGPT**
  1. Buka ChatGPT → **Settings** → **Data controls** → **Export data** → konfirmasi.
  2. Unduh berkas `.zip` dari tautan email.
  3. Di dalamnya biasanya ada `conversations.json` (atau pecahan `conversations-000.json`, `conversations-001.json`, ...).

- [ ] **Gemini (Google Takeout — hanya Gemini Apps)**
  1. Buka `takeout.google.com`.
  2. Tekan **Deselect all** (batalkan semua centang).
  3. Gulir ke **My Activity** (atau *Aktivitas Saya*) → centang **My Activity** saja.
  4. Klik tombol **All activity data included** pada baris My Activity → klik **Deselect all** → centang **hanya `Gemini Apps`** (atau *Aplikasi Gemini*) → OK.
  5. Pilih format `.zip` lalu unduh.
  6. Nama folder terlokalisasi tetap diterima sepanjang jalur folder mengandung kata `gemini` (misalnya `Takeout/My Activity/Gemini Apps/MyActivity.html` atau `Takeout/Aktivitas Saya/Aplikasi Gemini/AktivitasSaya.html`).

- [ ] **Claude.ai (termasuk ekspor terpisah per kategori)**
  1. Buka Claude.ai → **Settings** → **Privacy** → **Export data**.
  2. Unduh berkas dari tautan email.
  3. Sejak 2026, ekspor Claude bisa datang dalam dua bentuk:
     - **Bentuk gabungan:** satu `.zip` berisi `conversations.json`, `projects.json`, `users.json`.
     - **Bentuk terpisah per kategori (split export):** sebuah `manifest-*.json` ditambah satu `.zip` per kategori & part, misalnya:
       - `conversations-000.zip` (berisi obrolan) → **WAJIB diuji**
       - `projects-000.zip` (berisi `projects/<id>.json`) → **diuji terpisah** di CLI harness (di harness ini tersimpan sebagai `raw_only` karena proyek bukan obrolan)
       - Kategori lain (`memories-000.zip`, `frames-000.zip`, `claude_code_cloud-000.zip`, `light_metadata-000.zip`) → **bukan** member impor (abaikan saat impor normal; kalau ingin menguji perilaku `BLOCKED`, boleh dicoba sekali).
       - **Catatan:** Ekspor memori Markdown (`claude-memory-*.zip`) **bukan** ekspor akun lengkap.

---

## Langkah 3 · Taruh Berkas di Luar Repo & Siapkan Folder Run Baru

Semua berkas ekspor dan hasil run sementara harus ditaruh **di luar repo**, **bukan di OneDrive/cloud sync**, dan **bukan di folder data asli Mind Place** (`%LOCALAPPDATA%` / `%APPDATA%`).

> Jika komputer kamu tidak punya drive `D:\`, ganti `D:\mp-import-l1` pada semua perintah dengan drive lokal non-OneDrive, misalnya `C:\mp-import-l1`.

- [ ] Buat folder kerja dan folder ekspor:

```powershell
New-Item -ItemType Directory -Force -Path D:\mp-import-l1\exports | Out-Null
```

- [ ] Pastikan folder kerja bukan tautan/OneDrive (*reparse point*):

```powershell
(Get-Item D:\mp-import-l1).Attributes
```

*(Pastikan hasil tidak mencantumkan `ReparsePoint`. Jika mencantumkan `ReparsePoint`, pilih folder lokal lain di luar OneDrive.)*

- [ ] Pindahkan atau salin berkas `.zip` ekspor ke `D:\mp-import-l1\exports\`:
  - `D:\mp-import-l1\exports\chatgpt-export.zip`
  - `D:\mp-import-l1\exports\takeout.zip`
  - `D:\mp-import-l1\exports\claude-export.zip` (atau `conversations-000.zip` dan `projects-000.zip` jika split)
  *(Gunakan nama berkas asli milikmu di komputer saat mengetik perintah; **jangan** tulis nama berkas yang memuat email/identitas ke dalam template bukti.)*

- [ ] **Aturan folder run:** Setiap kali menjalankan perintah harness, selalu beri nama folder run **baru yang belum ada atau kosong** (misalnya `D:\mp-import-l1\run-chatgpt-vault-1`).
  - Folder induk `D:\mp-import-l1` **harus sudah ada** lebih dulu; subfolder `run-...` akan dibuat otomatis oleh harness.
  - Harness akan menolak jika folder run sudah berisi file, berada di dalam ekspor, atau berada di dalam folder data Mind Place asli.

---

## Langkah 4 · Build Harness Mode Vault (Direkomendasikan)

Mode `--vault` memakai alur **vault terenkripsi** (`import_trio_local_vault` di paket `mind-place-index` dengan fitur `sqlcipher-preview`).

- [ ] Build harness release (build pertama bisa memakan waktu sekitar 5–12 menit karena mengompilasi SQLCipher dan OpenSSL):

```powershell
cargo build --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault
```

- [ ] Pastikan perintah selesai dengan kode keluar `0` tanpa error.

---

## Langkah 5 · Uji CLI Mode Vault — ChatGPT (`.zip`)

Sesuaikan nama berkas `.zip` ChatGPT di komputer kamu, lalu jalankan ke folder run baru `run-chatgpt-vault-1`.

- [ ] Jalankan harness untuk ChatGPT:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault chatgpt D:\mp-import-l1\exports\chatgpt-export.zip D:\mp-import-l1\run-chatgpt-vault-1
```

- [ ] Periksa bahwa baris keluaran utama menunjukkan:
  - `mode=vault` dan `candidate_members=` minimal `1` (`conversations.json` atau `conversations-*.json`).
  - `run=1 already_complete=false ... scanned = projected + raw_only + rejected + source_removed`.
  - `run=2 already_complete=true ...` (menandakan uji ulang kedua **idempotent**, tidak ada tambahan duplikat).
  - `vault_objects raw=... raw_hash_mismatch=0 evidence=... evidence_mismatch=0 archive=... archive_mismatch=0`.
  - `RESULT=PASS (encrypted vault harness checks only; review the counts)`.
  - `lock_sentinels_removed=2`.
- [ ] **Normal di ChatGPT:** Jika muncul peringatan `Export nodes list no children; branch structure was derived from parent links`, itu **normal** untuk bentuk ekspor ChatGPT 2026 (catat jumlahnya saja).
- [ ] Salin angka & baris kategori (bebas isi obrolan) ke template bukti.

---

## Langkah 6 · Uji CLI Mode Vault — Gemini Takeout (`.zip`)

Sesuaikan nama berkas `.zip` Takeout di komputer kamu, lalu jalankan ke folder run baru `run-gemini-vault-1`.

- [ ] Jalankan harness untuk Gemini:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault gemini D:\mp-import-l1\exports\takeout.zip D:\mp-import-l1\run-gemini-vault-1
```

- [ ] Periksa baris keluaran utama:
  - `candidate_members=1` menunjuk ke berkas `.html` Gemini Apps (`MyActivity.html` atau versi bahasa lain yang mengandung `gemini`).
  - `run=1` dan `run=2 already_complete=true`.
  - `completeness={"partial": ...}` — **semua kartu Gemini berstatus `partial` secara desain**, karena log aktivitas Takeout tidak bisa membuktikan seluruh percakapan utuh.
  - `raw_hash_mismatch=0`, `evidence_mismatch=0`, `archive_mismatch=0`, `RESULT=PASS`, `lock_sentinels_removed=2`.
  - Perhatikan bagian `gemini_unread_time_line_shapes (distinct cards):`. Jika muncul baris pola waktu yang tidak terbaca (>= 3 kartu), catat **baris pola tersamarkan itu saja** di template bukti (baris tersebut sudah disamarkan, tidak berisi teks pesan).

---

## Langkah 7 · Uji CLI Mode Vault — Claude.ai (`.zip`)

Jalankan sesuai bentuk ekspor Claude yang kamu terima:

### Opsi A · Ekspor gabungan (satu `.zip`)

- [ ] Jalankan untuk satu berkas gabungan:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\claude-export.zip D:\mp-import-l1\run-claude-vault-1
```

### Opsi B · Ekspor terpisah per kategori (split export)

- [ ] Jalankan untuk part obrolan (`conversations-000.zip`; ulangi bila ada `conversations-001.zip`, dst. ke folder run baru):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\conversations-000.zip D:\mp-import-l1\run-claude-conv-vault-1
```

- [ ] Jalankan untuk part proyek (`projects-000.zip`, ke folder run baru tersendiri):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\projects-000.zip D:\mp-import-l1\run-claude-proj-vault-1
```

- [ ] **Yang harus diperiksa pada Claude:**
  - `users.json` dan `login_history.json` **tidak boleh** muncul di `candidate_members`.
  - Pada `projects-000.zip` (atau `projects.json`), semua record berstatus `raw_only` (`projected=0`, `vault_conversations=0`) dengan alasan `Claude project record preserved as raw evidence; projects are not conversations` — itu **normal** dan tetap harus `RESULT=PASS` di CLI harness.
  - Obrolan yang memiliki percabangan/edit (`parent_message_uuid` bercabang) berstatus `raw_only` secara desain.
  - Obrolan tanpa `parent_message_uuid` atau berisi blok `thinking` / `tool_use` berstatus `partial` secara desain.
  - Pastikan `raw_hash_mismatch=0`, `evidence_mismatch=0`, `archive_mismatch=0`, `run=2 already_complete=true`, `lock_sentinels_removed=2`.

---

## Langkah 8 · Uji Folder Hasil Ekstrak (+ Opsional Mode Plaintext Legacy)

Ulangi minimal **1 provider** menggunakan **folder hasil ekstrak** (bukan `.zip`) ke folder run baru, untuk membuktikan pembaca folder berperilaku sama dengan pembaca `.zip`.

- [ ] Ekstrak salah satu `.zip` ke folder baru di luar repo, misalnya `D:\mp-import-l1\exports\claude-extracted\` (atau `chatgpt-extracted\`). Untuk split `projects-000.zip`, pastikan folder `projects\` berada langsung di dalam folder ekstrak atau maksimal satu subfolder di bawahnya (misalnya `claude-extracted\projects-000\projects\<id>.json`), bukan bersarang lebih dalam.
- [ ] Jalankan mode vault pada folder tersebut (contoh untuk Claude):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\claude-extracted D:\mp-import-l1\run-claude-folder-vault-1
```

- [ ] Pastikan jumlah `scanned`, `projected`, `raw_only`, `rejected`, `raw_bytes_preserved`, dan `completeness` **sama persis** dengan uji `.zip` untuk sumber yang sama (jika ekspor split diekstrak menjadi satu folder berisi `conversations-000/` + `projects-000/`, jumlahnya adalah gabungan keduanya).

### Opsional · Uji Referensi Mode Plaintext Lama (`import_trio_local`)

Hanya bila diminta membandingkan dengan format plaintext Fase 1:
- Nama example-nya berbeda: `import_trio_local` di paket `mind-place-archive` (**tanpa** `--vault` dan **tanpa** `sqlcipher-preview`).

```powershell
cargo build --release -p mind-place-archive --example import_trio_local
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- claude D:\mp-import-l1\exports\claude-export.zip D:\mp-import-l1\run-claude-legacy-1
```

*(Pada mode legacy ini, baris keluaran memakai `imported=` / `deduplicated=`, menampilkan `member_receipt ... unpreserved_bytes=...`, dan `raw_blobs=... raw_blobs_hash_mismatch=0`.)*

---

## Langkah 9 · Arti Keluaran & Apa yang Harus Dilakukan Jika Gagal

### Arti status utama

| Istilah di Output | Artinya dalam bahasa sederhana |
| --- | --- |
| `RESULT=PASS` | Verifikasi otomatis harness lulus: jumlah cocok, run ke-2 idempotent (`already_complete=true`), dan semua byte mentah cocok dengan hash SHA-256 namanya (`mismatch=0`). Tetap periksa angka jumlahnya apakah masuk akal dibanding isi ekspor asli kamu. |
| `raw_only` | Data mentah percakapan/proyek **tetap disimpan utuh dan terverifikasi**, tetapi tidak dijadikan obrolan di daftar pembaca (misal: proyek Claude, obrolan Claude yang diedit/bercabang, atau struktur DAG ChatGPT yang rusak/inkonsisten). |
| `partial` (di `completeness`) | Obrolan tampil di pembaca, tetapi kelengkapannya tidak bisa dijamin 100% dari berkas ekspor (misal: kartu Gemini Takeout, pesan Claude dengan blok `thinking`/`tool_use` atau tanpa tautan induk). Mind Place menandainya `partial`, tidak pernah menebak isi yang hilang. |
| `source_removed` | (Hanya muncul jika sumber pernah dihapus lewat *Forget*; pada run kosong baru nilainya `0`). |
| `RESULT=BLOCKED` | Harness tidak menemukan berkas kandidat (`candidate_members=0`). |

### Jika terjadi error atau hasil tidak terduga

- **`E_PROVIDER_MISMATCH`:**
  Kamu menjalankan nama provider yang tertukar (ChatGPT dan Claude sama-sama memakai nama berkas `conversations.json`). **Tindakan:** buat nama folder run **baru** yang kosong dan ulangi dengan provider yang benar. Jika kamu yakin provider sudah benar, catat dan laporkan — berarti tata letak ekspor dari vendor berubah.
- **`RESULT=BLOCKED` (`candidate_members=0`):**
  Tata letak folder/file di dalam ekspor tidak cocok dengan pola yang dikenal. **Tindakan:** catat **hanya struktur nama folder dan nama file umum** (tanpa isi percakapan dan tanpa nama file yang memuat email/nama pribadi) lalu laporkan.
- **`Error: Os { code: 2, ... }` saat baru mulai:**
  Folder induk (misalnya `D:\mp-import-l1`) belum dibuat. Jalankan `New-Item -ItemType Directory -Force D:\mp-import-l1` lebih dulu.
- **`Error: "the disposable directory must be new or empty"`:**
  Folder run yang kamu berikan sudah berisi berkas dari run sebelumnya. Selalu ganti ke nama folder run baru (`...-2`, `...-3`).
- **`E_MEMBERS` (lebih dari 1.000 file dalam satu job):**
  Misalnya `projects-000.zip` punya > 1.000 file `projects/<id>.json`. Catat jumlah perkiraan berkas dan kode error ini di laporan.
- **Sharing violation / gagal buka berkas karena terkunci (`EBUSY` / `EACCES`):**
  Bisa disebabkan antivirus memindai `.zip` atau vault. Catat error, coba kecualikan/jeda pemindaian hanya pada `D:\mp-import-l1\`, ulangi ke folder run baru, dan catat status AV pada template bukti.
- **Ingin membagikan contoh struktur bug tanpa membocorkan data pribadi:**
  Jangan pernah mengirim ekspor asli! Jalankan tool sanitizer dulu pada salinan ekspor itu ke luar repo, lalu **baca sendiri** daftar `RESIDUAL METADATA` di terminal dan file report JSON sebelum memutuskan membagikannya:

```powershell
node scripts/import-sanitizer/cli.mjs --input D:\mp-import-l1\exports\claude-export.zip --output D:\mp-import-l1\sanitized-claude.zip --report D:\mp-import-l1\sanitized-claude-report.json
```

> **Jangan pernah** mengedit kode sumber di checkout lokal supaya run terlihat lulus. Jika ada bug produk, laporkan di template bukti agar diperbaiki lewat unit cloud.

---

## Langkah 10 · Bagian Terpisah: Uji Lewat UI App (`Import dialog`)

> **Status jujur pada commit `afe2045` (`integration/r1-curation`):**
> - Backend Tauri sudah lengkap: native picker **G6** (`pick_import_source`), vault routing (`inspect_import_source`, `start_import`, `start_import_batch`, `cancel_import`) sudah terpasang di Rust.
> - **NAMUN dialog UI `Archive > Import` di frontend belum tersedia** di cabang ini (masih menunggu PR #215 `MP-UI2-06` dan PR UI Import dialog).
> - Selama dialog UI tersebut belum mendarat di app, seluruh poin uji UI di bawah harus dicatat sebagai **`NOT_RUN`** (atau **`BLOCKED` karena UI Import dialog belum ada**). Jangan memakai tombol lama *"Import legacy archive"* atau *"Import a generic transcript"* untuk menggantikan uji ini, karena keduanya jalur berbeda.

Jika kamu sedang menguji commit/build yang **sudah memiliki dialog `Archive > Import`**, jalankan langkah berikut **sendiri** (agen tidak pernah melihat atau mengetik PIN):

- [ ] **10.1 · Buka app & buka kunci vault sendiri**
  1. Jalankan app Mind Place (disarankan memakai profil uji terpisah / sudah memiliki cadangan sebelum uji UI).
  2. Ketik PIN / rahasia vault **sendiri** langsung di layar pembuka kunci app.

- [ ] **10.2 · Uji Native Picker G6 & Penolakan Jalur Berisiko**
  1. Buka **Archive** → klik **Import** (Impor).
  2. Pilih provider (`ChatGPT` / `Claude` / `Gemini`).
  3. *(Uji negatif opsional)* Coba pilih berkas yang ditaruh di folder **OneDrive** atau drive jaringan: pastikan app menolak dengan pesan yang jelas meminta salin ke folder lokal, dan tidak membuka akses webview bebas.
  4. Pilih `.zip` (atau folder ekstrak) ekspor asli dari `D:\mp-import-l1\exports\`. Untuk Claude split export, pilih beberapa `.zip` obrolan (maksimal 8 sekaligus) atau folder hasil ekstrak. Pastikan di layar Review hanya tampil **nama berkas**, bukan alamat folder lengkap, dan tanpa isi pesan/hash mentah.
  5. *(Uji negatif Claude)* Jika hanya memilih `projects-000.zip` tanpa berkas obrolan di UI app, app memang diharapkan menolak dengan pesan tidak ada berkas obrolan (`E_IMPORT_NO_MEMBERS`).

- [ ] **10.3 · Uji Konfirmasi PIN & Impor Penuh**
  1. Periksa jumlah kandidat dan catatan bahwa impor ekspor lama menjadikannya versi aktif (tanpa menggeser hasil tangkapan langsung/*live capture*).
  2. Saat diminta konfirmasi, **ketik PIN kamu sendiri** di dialog app.
  3. Pastikan progres hanya menampilkan hitungan (`staging` → `verified` → `publishing` → `finishing`), lalu hasil muncul di Archive dan bisa dicari.

- [ ] **10.4 · Uji Kunci Vault (`Lock`) di Tengah Impor & Lanjut Ulang (*Resume*)**
  1. Mulai impor ekspor yang cukup besar (agar kamu punya waktu menekan Lock saat fase publikasi berjalan).
  2. Saat progres sedang berjalan, tekan **Lock** (Kunci) di app.
  3. Pastikan proses langsung berhenti aman dan app kembali ke layar terkunci (tidak macet/*hang*).
  4. Ketik PIN kamu **sendiri** untuk membuka kunci lagi, buka dialog Import, pilih kembali ekspor yang sama lewat picker (token pilihan lama terhapus saat Lock), lalu jalankan ulang.
  5. Pastikan impor melanjutkan/menyelesaikan sisa data dengan aman tanpa duplikasi atau kerusakan vault.

- [ ] **10.5 · Uji Otorisasi Kedaluwarsa (`E_IMPORT_AUTH_EXPIRED`) & Lanjut Ulang**
  - Secara desain, otorisasi sekali ketik PIN berlaku **1 jam** (`3600` detik).
  - Jika sebuah impor sangat besar (> 1 jam) atau batch multi-part melewati batas 1 jam sebelum selesai:
    1. Pastikan part/job yang melewati batas waktu berhenti aman dengan pesan perlu konfirmasi ulang (*"needs confirmation again"*), dan item yang sudah terbit **tidak hilang**.
    2. Konfirmasi ulang dengan **mengetik PIN kamu sendiri** di app dan lanjutkan sisa impor hingga selesai.
  - Jika semua ekspormu selesai jauh di bawah 1 jam dan skenario kedaluwarsa tidak terpicu pada build rilis, catat bagian 10.5 sebagai `NOT_RUN` (jelaskan selesai < 1 jam; skenario kedaluwarsa tidak dipicu tanpa build uji khusus).

---

## Langkah 11 · Bersih-bersih & Kirim Template Bukti

Run sementara menyimpan salinan data percakapan kamu (dalam plaintext pada mode lama, dan dalam vault terenkripsi yang kuncinya terbungkus akun Windows pada mode vault). **Hapus seluruh folder run setelah mencatat hasilnya.**

- [ ] Hapus semua folder run sementara:

```powershell
Remove-Item -Recurse -Force D:\mp-import-l1\run-*
```

- [ ] Cek apakah ada sisa berkas kunci kosong `.mp9c-*.lock` di `D:\mp-import-l1\` (seharusnya sudah terhapus otomatis oleh `lock_sentinels_removed=2`; hapus bila masih ada sisa karena run terhenti paksa):

```powershell
Get-ChildItem -Force D:\mp-import-l1 -Filter ".mp9c-*"
```

Jika ada sisa `.mp9c-*.lock`:

```powershell
Remove-Item -Force D:\mp-import-l1\.mp9c-*.lock
```

- [ ] Buka [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md), salin blok template, isi angkanya, periksa checklist privasi, lalu kirimkan kembali ke sesi agen.

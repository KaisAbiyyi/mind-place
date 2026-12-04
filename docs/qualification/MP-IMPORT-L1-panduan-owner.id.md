# Panduan L1 untuk Owner: Uji Impor Ekspor Asli (`MP-IMPORT-L1` / `MP-R1-WP01`)

Panduan ini disiapkan agar kamu bisa menjalankan uji kualifikasi lokal **L1** sendiri di **Windows x64** pada **ekspor asli** (ChatGPT, Gemini, dan Claude) ke arsip sementara yang terpisah.

- **Status saat dokumen ini dibuat:** `NOT_RUN` (belum ada laporan ekspor asli dari owner).
- **Versi runbook teknis lengkap (Bahasa Indonesia):** [`MP-R1-WP01-import-trio-local-runbook.id.md`](MP-R1-WP01-import-trio-local-runbook.id.md)
- **Aturan privasi & kunci vault:** Agen tidak pernah menjalankan L1 pada ekspor asli, tidak pernah membaca berkas ekspor asli, dan tidak pernah meminta atau menyimpan PIN/kunci vault. Saat menguji UI app, **kamu sendiri yang mengetik PIN langsung di app**.
- **Template bukti:** Setelah selesai, salin dan isi hanya [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md) tanpa isi obrolan, judul, email, atau nama file yang memuat identitas.

---

## Peta Urutan Kerja (Ekspor Lokal Siap + Worktree Khusus)

Jika ekspor aslimu sudah siap di sebuah folder lokal (`<FOLDER-EKSPOR-ASLI>`, isi sendiri jalurnya di komputer kamu) dan kamu mengerjakannya dari **worktree Git khusus**, ikuti urutan berikut:

- [ ] **Langkah 1:** Buat & masuk ke **worktree Git khusus** untuk L1 + cek SHA & alat (`rustc`, `cargo`, `node`)
- [ ] **Langkah 2:** Cek `<FOLDER-EKSPOR-ASLI>` (pastikan non-OneDrive) & buat folder run sementara `D:\mp-import-l1`
- [ ] **Langkah 3:** *(Kondisional — LEWATI kecuali sebuah run gagal `EBUSY` / `EACCES`)* Tutorial exclude / pause sementara Windows Antivirus hanya untuk `D:\mp-import-l1`
- [ ] **Langkah 4:** Build harness mode vault terenkripsi di worktree khusus
- [ ] **Langkah 5:** Jalankan harness mode vault untuk **ChatGPT** (`.zip`)
- [ ] **Langkah 6:** Jalankan harness mode vault untuk **Gemini Takeout** (`.zip`)
- [ ] **Langkah 7:** Jalankan harness mode vault untuk **Claude.ai** (`.zip` / split parts)
- [ ] **Langkah 8:** Ulangi 1 provider dengan **folder hasil ekstrak** (+ opsional mode plaintext lama)
- [ ] **Langkah 9:** Pahami arti keluaran dan apa yang dilakukan jika gagal
- [ ] **Langkah 10:** Uji terpisah lewat **UI App** (Import dialog, kunci vault, otorisasi kedaluwarsa, lanjut ulang)
- [ ] **Langkah 11:** Bersih-bersih folder sementara, cabut pengecualian AV jika pernah ditambahkan, tutup worktree uji (bila selesai), lalu kirim template bukti terisi

---

## Langkah 1 · Siapkan Worktree Git Khusus & Cek Alat

Karena kamu mengerjakan L1 di **worktree khusus**, buat worktree itu di luar `<FOLDER-EKSPOR-ASLI>` dan di luar `D:\mp-import-l1\` (misalnya `D:\mind-place-l1-qual`).

> Jika kamu sudah berada di worktree yang diinginkan pada SHA yang tepat, lewati pembuatan worktree dan langsung ke langkah cek SHA di bawah.

- [ ] Dari folder checkout repo utama (`<FOLDER-REPO>`), ambil pembaruan terbaru dari GitHub:

```powershell
git fetch origin
```

- [ ] Buat worktree khusus dalam mode baca-saja (`--detach`) pada branch/SHA yang hendak diuji (contoh menguji `origin/integration/r1-curation`, atau ganti dengan SHA/branch PR target):

```powershell
git worktree add --detach D:\mind-place-l1-qual origin/integration/r1-curation
```

- [ ] Pindah ke direktori worktree khusus tersebut:

```powershell
Set-Location D:\mind-place-l1-qual
```

- [ ] Catat exact SHA yang diuji dan pastikan status kerja bersih:

```powershell
git rev-parse HEAD
```

```powershell
git status
```

- [ ] Catat versi Windows dan pastikan `rustc`, `cargo`, dan `node` tersedia:

```powershell
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, OSArchitecture
```

```powershell
rustc --version
```

```powershell
node --version
```

> **Jika `rustc` / `cargo` tidak dikenali di jendela PowerShell itu**, aktifkan folder `.cargo\bin` untuk sesi PowerShell saat ini:

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
```

---

## Langkah 2 · Cek `<FOLDER-EKSPOR-ASLI>` & Buat Folder Run Kosong

Pada semua perintah di panduan ini, ganti `<FOLDER-EKSPOR-ASLI>` dengan jalur folder lokal tempat ekspor aslimu disimpan di komputer kamu.

1. **Jangan** edit, ubah nama isi dalam `.zip`, atau buka-lalu-rezip berkas ekspor asli.
2. **Jangan** menaruh folder `run-*` di dalam `<FOLDER-EKSPOR-ASLI>` (taruh semua `run-*` di folder terpisah `D:\mp-import-l1\`).
3. Jika jalur `<FOLDER-EKSPOR-ASLI>` mengandung **spasi**, selalu apit dengan tanda kutip `"..."` di setiap perintah PowerShell.

- [ ] Lihat daftar berkas/folder di `<FOLDER-EKSPOR-ASLI>` (hanya kamu yang melihat; jangan tempel daftar nama file yang memuat email/identitas ke laporan):

```powershell
Get-ChildItem "<FOLDER-EKSPOR-ASLI>"
```

- [ ] Pastikan `<FOLDER-EKSPOR-ASLI>` bukan folder OneDrive / *reparse point*:

```powershell
(Get-Item "<FOLDER-EKSPOR-ASLI>").Attributes
```

*(Pastikan hasil tidak mengandung `ReparsePoint`. Jika ada `ReparsePoint`, salin dulu berkas ekspor ke folder lokal non-OneDrive, misalnya `D:\mp-import-l1\exports\`.)*

- [ ] Buat folder run terpisah `D:\mp-import-l1` (atau `C:\mp-import-l1` jika tidak ada drive `D:`) dan pastikan juga bukan *reparse point*:

```powershell
New-Item -ItemType Directory -Force -Path D:\mp-import-l1 | Out-Null
```

```powershell
(Get-Item D:\mp-import-l1).Attributes
```

- [ ] **Aturan folder run:** Setiap kali menjalankan perintah harness, gunakan nama subfolder **baru yang belum ada atau kosong** di dalam `D:\mp-import-l1\`, misalnya `D:\mp-import-l1\run-chatgpt-vault-1`. Folder induk `D:\mp-import-l1` harus sudah dibuat lebih dulu (perintah di atas), sedangkan subfolder `run-...` akan dibuat otomatis oleh harness.

<details>
<summary>Referensi opsional cara meminta ekspor baru (lewati jika berkas ekspor sudah siap)</summary>

- **ChatGPT:** Settings → Data controls → Export data (`.zip` via email; berisi `conversations.json` atau `conversations-000.json`, ...).
- **Gemini:** Google Takeout (`takeout.google.com`) → *Deselect all* → centang **My Activity** saja → *All activity data included* → pilih **hanya `Gemini Apps`** → `.zip` (jalur terlokalisasi tetap valid selama ada kata `gemini` di jalur folder).
- **Claude.ai:** Settings → Privacy → Export data. Sejak 2026 bisa datang sebagai satu `.zip` gabungan **atau** terpisah (*split*): `manifest-*.json` + `.zip` per kategori (`conversations-000.zip`, `projects-000.zip`, `memories-000.zip`, `frames-000.zip`, `claude_code_cloud-000.zip`, `light_metadata-000.zip`). Hanya `conversations-NNN.zip` dan `projects-NNN.zip` yang diimpor; kategori lain dan `claude-memory-*.zip` (Markdown) bukan member impor.

</details>

---

## Langkah 3 · *(Kondisional — LEWATI kecuali run gagal `EBUSY` / `EACCES`)* Tutorial Exclude & Pause Windows Antivirus

> **PENTING — BACA ATURAN INI:**
> - **Lewati langkah ini pada percobaan awal.** Biarkan Windows Antivirus aktif normal.
> - **Antivirus tidak dimatikan total dalam keadaan apa pun.**
> - Pengecualian (*exclusion*) atau jeda sementara hanya boleh diterapkan pada folder run sementara **`D:\mp-import-l1`**, dan **HANYA bila sebuah run gagal karena *sharing violation* (`EBUSY` / `EACCES`)**.
> - **Jangan pernah** menambahkan folder arsip/ekspor asli (`<FOLDER-EKSPOR-ASLI>`) ke daftar pengecualian antivirus: folder tersebut berisi data pribadi asli sehingga pemindaian di sana harus tetap berjalan normal.
> - **Jangan** menambahkan folder kompilasi `target` Rust ke daftar pengecualian antivirus.

### Opsi A · Tambahkan Pengecualian Folder untuk `D:\mp-import-l1` saja (jika terjadi `EBUSY` / `EACCES`)

#### Cara lewat UI Windows Security (tanpa perintah admin)

- [ ] Tekan tombol **Start** → ketik **Windows Security** → tekan **Enter**.
- [ ] Klik **Virus & threat protection**.
- [ ] Di bawah *Virus & threat protection settings*, klik **Manage settings**.
- [ ] Gulir ke bawah ke bagian **Exclusions** → klik **Add or remove exclusions**.
- [ ] Klik **+ Add an exclusion** → pilih **Folder** → tambahkan **hanya** folder run sementara: `D:\mp-import-l1`.
- [ ] Catat di template bukti bahwa **exclusion sementara pada `D:\mp-import-l1` ditambahkan karena error `EBUSY` / `EACCES`**.

#### Cara lewat PowerShell (harus "Run as Administrator")

- [ ] Tambahkan exclusion hanya untuk `D:\mp-import-l1`:

```powershell
Add-MpPreference -ExclusionPath "D:\mp-import-l1"
```

- [ ] Cek daftar exclusion yang aktif (jalankan di **PowerShell Administrator**; pada PowerShell non-admin akan tampil `N/A: Must be an administrator to view exclusions` — alternatifnya cek lewat UI *Windows Security → Exclusions*):

```powershell
Get-MpPreference | Select-Object -ExpandProperty ExclusionPath
```

*(Nanti di Langkah 11, cabut kembali exclusion `D:\mp-import-l1` yang ditambahkan ini dan verifikasi ulang dengan `Get-MpPreference`.)*

### Opsi B · Pause Sementara *Real-time protection* (hanya jika Opsi A tetap gagal `EBUSY` / `EACCES`)

> Antivirus tidak dimatikan total dalam keadaan apa pun. Pada Windows 11 dengan **Tamper Protection** aktif, penonaktifan sementara *Real-time protection* hanya bisa dilakukan lewat UI **Windows Security**:

- [ ] Buka **Windows Security** → **Virus & threat protection** → **Manage settings** (di bawah *Virus & threat protection settings*).
- [ ] Geser sakelar **Real-time protection** ke **Off** sebentar (setujui prompt UAC *Yes*). *(Jika memakai antivirus pihak ketiga, buka panel antivirus tersebut dan jeda pemindaian hanya sementara pada `D:\mp-import-l1`.)*
- [ ] **Segera** ulangi satu run yang gagal tadi ke folder `D:\mp-import-l1\run-...` baru, lalu geser **Real-time protection** kembali ke **On** begitu run itu selesai. Jangan membuka berkas asing atau mengunduh apa pun selama jeda singkat tersebut.
- [ ] Catat status AV (*jeda real-time sementara karena `EBUSY` / `EACCES`*) di template bukti.

---

## Langkah 4 · Build Harness Mode Vault di Worktree Khusus

Mode `--vault` menjalankan **vault terenkripsi** (`import_trio_local_vault` di paket `mind-place-index` dengan fitur `sqlcipher-preview`). Pastikan terminal masih berada di worktree khusus (`D:\mind-place-l1-qual`).

- [ ] Build harness release (build pertama di worktree baru memakan waktu sekitar 5–12 menit karena mengompilasi SQLCipher dan vendored OpenSSL tanpa mencetak progres per file):

```powershell
cargo build --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault
```

- [ ] Pastikan perintah selesai dengan kode keluar `0`.

---

## Langkah 5 · Uji CLI Mode Vault — ChatGPT (`.zip`)

Ganti `<FOLDER-EKSPOR-ASLI>` dan `<nama-file-chatgpt>.zip` dengan jalur dan nama berkas ChatGPT milikmu.

- [ ] Jalankan harness untuk ChatGPT:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault chatgpt "<FOLDER-EKSPOR-ASLI>\<nama-file-chatgpt>.zip" D:\mp-import-l1\run-chatgpt-vault-1
```

- [ ] Periksa baris keluaran utama:
  - `mode=vault` dan `candidate_members=` minimal `1` (`conversations.json` atau `conversations-*.json`).
  - `run=1 already_complete=false ... scanned = projected + raw_only + rejected + source_removed`.
  - `run=2 already_complete=true ...` (uji ulang otomatis ke-2 bersifat **idempotent**, nol duplikat).
  - `vault_objects raw=... raw_hash_mismatch=0 evidence=... evidence_mismatch=0 archive=... archive_mismatch=0`.
  - `RESULT=PASS (encrypted vault harness checks only; review the counts)`.
  - `lock_sentinels_removed=2`.
- [ ] **Normal di ChatGPT 2026:** Peringatan `Export nodes list no children; branch structure was derived from parent links` wajar muncul — catat jumlahnya saja.
- [ ] Salin angka & baris kategori (bebas isi obrolan) ke template bukti.

---

## Langkah 6 · Uji CLI Mode Vault — Gemini Takeout (`.zip`)

Ganti `<FOLDER-EKSPOR-ASLI>` dan `<nama-file-gemini>.zip` dengan jalur dan nama berkas Takeout Gemini milikmu.

- [ ] Jalankan harness untuk Gemini:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault gemini "<FOLDER-EKSPOR-ASLI>\<nama-file-gemini>.zip" D:\mp-import-l1\run-gemini-vault-1
```

- [ ] Periksa baris keluaran utama:
  - `candidate_members=1` menunjuk ke `.html` Gemini Apps (`MyActivity.html` atau terjemahannya yang mengandung `gemini`).
  - `run=1` dan `run=2 already_complete=true`.
  - `completeness={"partial": ...}` — **semua kartu Gemini memang `partial` secara desain**.
  - `raw_hash_mismatch=0`, `evidence_mismatch=0`, `archive_mismatch=0`, `RESULT=PASS`, `lock_sentinels_removed=2`.
  - Periksa bagian `gemini_unread_time_line_shapes (distinct cards):`. Jika muncul baris pola waktu yang tidak terbaca (>= 3 kartu), catat **baris pola tersamarkan itu saja** di template bukti.

---

## Langkah 7 · Uji CLI Mode Vault — Claude.ai (`.zip`)

Pilih sesuai bentuk berkas Claude yang ada di `<FOLDER-EKSPOR-ASLI>`:

### Opsi A · Jika ekspor Claude berbentuk satu `.zip` gabungan

- [ ] Jalankan untuk berkas gabungan:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude "<FOLDER-EKSPOR-ASLI>\<nama-file-claude>.zip" D:\mp-import-l1\run-claude-vault-1
```

### Opsi B · Jika ekspor Claude berbentuk terpisah (*split export*: `conversations-*.zip`, `projects-*.zip`, dll.)

- [ ] Jalankan untuk part obrolan (`conversations-000.zip`; jika ada `conversations-001.zip` dst., ulangi masing-masing ke folder run baru):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude "<FOLDER-EKSPOR-ASLI>\conversations-000.zip" D:\mp-import-l1\run-claude-conv-vault-1
```

- [ ] Jalankan untuk part proyek (`projects-000.zip`, ke folder run baru tersendiri):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude "<FOLDER-EKSPOR-ASLI>\projects-000.zip" D:\mp-import-l1\run-claude-proj-vault-1
```

*(Abaikan `memories-*.zip`, `frames-*.zip`, `claude_code_cloud-*.zip`, dan `light_metadata-*.zip` karena bukan member impor; kalau ingin memverifikasi `RESULT=BLOCKED`, boleh jalankan `memories-000.zip` ke folder run baru sekali.)*

- [ ] **Yang harus diperiksa pada Claude:**
  - `users.json` dan `login_history.json` **tidak boleh** masuk ke `candidate_members`.
  - Pada `projects-000.zip` (atau `projects.json`), semua record berstatus `raw_only` (`projected=0`, `vault_conversations=0`) dengan alasan `Claude project record preserved as raw evidence; projects are not conversations` — itu **normal** dan di CLI harness tetap harus `RESULT=PASS`.
  - Obrolan yang memiliki edit/percabangan (`parent_message_uuid` bercabang) berstatus `raw_only` secara desain.
  - Obrolan tanpa `parent_message_uuid` atau berisi blok `thinking` / `tool_use` berstatus `partial` secara desain.
  - Pastikan `raw_hash_mismatch=0`, `evidence_mismatch=0`, `archive_mismatch=0`, `run=2 already_complete=true`, `lock_sentinels_removed=2`.

---

## Langkah 8 · Uji Folder Hasil Ekstrak (+ Opsional Mode Plaintext Legacy)

Ulangi minimal **1 provider** menggunakan **folder hasil ekstrak** ke folder run baru, agar terbukti pembaca folder sama dengan pembaca `.zip`.

- [ ] Ekstrak salah satu `.zip` dari `<FOLDER-EKSPOR-ASLI>` ke folder uji sementara di `D:\mp-import-l1\extracted-test\`, misalnya `D:\mp-import-l1\extracted-test\claude\` (jangan ubah atau hapus `.zip` asli di `<FOLDER-EKSPOR-ASLI>`!).
  - Untuk split `projects-000.zip`, pastikan folder `projects\` berada langsung di dalam folder ekstrak atau maksimal satu subfolder di bawahnya (misalnya `D:\mp-import-l1\extracted-test\claude\projects-000\projects\<id>.json`), jangan bersarang lebih dalam.
- [ ] Jalankan mode vault pada folder ekstrak tersebut:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\extracted-test\claude D:\mp-import-l1\run-claude-folder-vault-1
```

- [ ] Pastikan angka `scanned`, `projected`, `raw_only`, `rejected`, `raw_bytes_preserved`, dan `completeness` cocok dengan hasil `.zip` yang sama.

### Opsional · Uji Referensi Mode Plaintext Lama (`import_trio_local`)

Hanya jika perlu membandingkan dengan arsip plaintext Fase 1 (`import_trio_local` di paket `mind-place-archive`, **tanpa** `--vault` dan **tanpa** `sqlcipher-preview`):

```powershell
cargo build --release -p mind-place-archive --example import_trio_local
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- claude "<FOLDER-EKSPOR-ASLI>\<nama-file-claude>.zip" D:\mp-import-l1\run-claude-legacy-1
```

*(Mode legacy memakai `imported=` / `deduplicated=`, menampilkan `member_receipt ... unpreserved_bytes=...`, dan `raw_blobs=... raw_blobs_hash_mismatch=0`.)*

---

## Langkah 9 · Arti Keluaran & Apa yang Harus Dilakukan Jika Gagal

| Istilah di Output | Artinya dalam bahasa sederhana |
| --- | --- |
| `RESULT=PASS` | Verifikasi otomatis harness lulus: jumlah cocok, run ke-2 idempotent (`already_complete=true`), dan semua byte mentah cocok dengan hash SHA-256 namanya (`mismatch=0`). Tetap periksa apakah angkanya masuk akal terhadap isi ekspor aslimu. |
| `raw_only` | Data mentah percakapan/proyek **tetap disimpan utuh dan terverifikasi**, tetapi tidak dijadikan obrolan di daftar pembaca (misal: proyek Claude, obrolan Claude yang diedit/bercabang, atau DAG ChatGPT yang inkonsisten). |
| `partial` (di `completeness`) | Obrolan tampil di pembaca, tetapi kelengkapannya tidak bisa dibuktikan 100% dari ekspor (misal: kartu Gemini Takeout, pesan Claude dengan blok `thinking`/`tool_use` atau tanpa tautan induk). Mind Place menandainya `partial`, tidak pernah mengarang isi yang hilang. |
| `source_removed` | Hanya muncul jika sumber pernah dihapus lewat *Forget*; pada run baru nilainya `0`. |
| `RESULT=BLOCKED` | Tidak ada berkas kandidat ditemukan (`candidate_members=0`). |

### Jika terjadi error atau hasil tidak terduga

- **`E_PROVIDER_MISMATCH`:** Provider tertukar (`chatgpt` vs `claude`, keduanya memakai `conversations.json`). Buat nama folder run **baru** yang kosong dan ulangi dengan provider yang benar. Jika yakin provider sudah benar, catat dan laporkan — berarti tata letak vendor berubah.
- **`RESULT=BLOCKED` (`candidate_members=0`):** Catat **hanya struktur nama folder dan nama file umum** (tanpa isi pesan dan tanpa nama file yang memuat identitas/email) lalu laporkan.
- **`Error: Os { code: 2, ... }` saat baru mulai:** Folder induk `D:\mp-import-l1` belum ada. Jalankan `New-Item -ItemType Directory -Force -Path D:\mp-import-l1 | Out-Null` lebih dulu.
- **`Error: "the disposable directory must be new or empty"`:** Folder run sudah terisi. Ganti nama folder run (`...-2`, `...-3`).
- **`E_MEMBERS` (> 1.000 file dalam satu job):** Misal `projects-000.zip` berisi lebih dari 1.000 file `projects/<id>.json`. Catat perkiraan jumlah file dan kode error ini.
- **Sharing violation (`EBUSY` / `EACCES`):** Barulah jalankan **Langkah 3 (Kondisional)** untuk menambahkan pengecualian (atau jeda singkat) hanya pada `D:\mp-import-l1`, ulangi ke folder run **baru**, dan catat di template bukti.
- **Ingin membagikan contoh struktur bug tanpa data pribadi:** Jalankan sanitizer terlebih dahulu ke luar `<FOLDER-EKSPOR-ASLI>` dan luar repo, lalu **baca sendiri** daftar `RESIDUAL METADATA` di terminal dan JSON report sebelum membagikan:

```powershell
node scripts/import-sanitizer/cli.mjs --input "<FOLDER-EKSPOR-ASLI>\<nama-file-claude>.zip" --output D:\mp-import-l1\sanitized-claude.zip --report D:\mp-import-l1\sanitized-claude-report.json
```

> **Jangan pernah** mengubah kode sumber di worktree lokal agar run terlihat lulus. Laporkan temuan supaya diperbaiki di unit cloud.

---

## Langkah 10 · Bagian Terpisah: Uji Lewat UI App (`Import dialog`)

> **Status jujur pada commit `afe2045` (`integration/r1-curation`):**
> - Backend Tauri sudah lengkap: native picker **G6** (`pick_import_source`), vault routing (`inspect_import_source`, `start_import`, `start_import_batch`, `cancel_import`) sudah ada di Rust.
> - **NAMUN dialog UI `Archive > Import` di frontend belum tersedia** di cabang ini (masih menunggu PR #215 `MP-UI2-06` dan PR UI Import dialog).
> - Selama dialog UI tersebut belum mendarat di app, seluruh poin uji UI di bawah dicatat sebagai **`NOT_RUN`** (atau **`BLOCKED` karena UI Import dialog belum ada**). Jangan memakai tombol lama *"Import legacy archive"* atau *"Import a generic transcript"* sebagai pengganti.

Saat menguji commit/build yang **sudah memiliki dialog `Archive > Import`**, jalankan langkah berikut **sendiri** (agen tidak pernah menyentuh PIN):

- [ ] **10.1 · Buka app & buka kunci vault sendiri** (ketik PIN/rahasia langsung di layar pembuka kunci app; disarankan pakai profil uji/cadangan).
- [ ] **10.2 · Uji Picker G6 & penolakan jalur berisiko:**
  1. Buka **Archive** → klik **Import** → pilih provider.
  2. *(Uji negatif opsional)* Coba pilih file dari folder **OneDrive** atau drive jaringan: pastikan ditolak dengan pesan jelas meminta salin ke folder lokal.
  3. Pilih `.zip` (atau folder ekstrak) dari `<FOLDER-EKSPOR-ASLI>`. Untuk Claude split export, multi-pilih hingga 8 `.zip` obrolan sekaligus atau pilih folder hasil ekstrak gabungan. *(Catatan: memilih hanya `projects-000.zip` di UI app memang diharapkan menolak dengan `E_IMPORT_NO_MEMBERS`.)*
  4. Pastikan UI hanya menampilkan **nama berkas**, tanpa path lengkap dan tanpa hash/isi pesan.
- [ ] **10.3 · Ketik PIN sendiri & jalankan impor penuh:**
  1. Periksa angka di layar Review dan catatan bahwa impor ekspor lama menjadikannya versi aktif (tanpa menggeser live capture).
  2. **Ketik PIN kamu sendiri** di dialog konfirmasi app → pantau progres hanya angka → cek obrolan muncul di Archive dan dapat dicari.
- [ ] **10.4 · Uji Kunci Vault (`Lock`) di tengah impor & lanjut ulang (*Resume*):**
  1. Mulai impor ekspor besar, tekan **Lock** saat publikasi berjalan → pastikan impor berhenti aman dan app terkunci (tidak macet).
  2. Ketik PIN **sendiri** untuk membuka kunci lagi, pilih kembali ekspor lewat picker, lalu lanjutkan → pastikan berlanjut konvergen tanpa duplikasi.
- [ ] **10.5 · Uji Otorisasi Kedaluwarsa (`E_IMPORT_AUTH_EXPIRED`) & Lanjut Ulang:**
  - Batas waktu satu kali otorisasi PIN adalah **1 jam** (`3600` detik). Jika impor sangat besar atau batch multi-part melewati 1 jam, pastikan berhenti aman dengan pesan butuh konfirmasi ulang (*"needs confirmation again"*) tanpa menghilangkan item yang sudah terbit, lalu ketik PIN **sendiri** lagi untuk melanjutkan. Jika semua ekspormu selesai di bawah 1 jam dan batas waktu tidak terpicu, catat bagian ini sebagai `NOT_RUN`.

---

## Langkah 11 · Bersih-bersih, Cabut Exclusion AV (Jika Ditambahkan), & Tutup Worktree

- [ ] Hapus seluruh folder run sementara dan folder ekstrak uji di `D:\mp-import-l1\`:

```powershell
Remove-Item -Recurse -Force D:\mp-import-l1\run-*
```

```powershell
Remove-Item -Recurse -Force D:\mp-import-l1\extracted-test -ErrorAction SilentlyContinue
```

- [ ] Pastikan tidak ada sisa file kunci kosong `.mp9c-*.lock` di `D:\mp-import-l1\`:

```powershell
Get-ChildItem -Force D:\mp-import-l1 -Filter ".mp9c-*"
```

Jika ada sisa `.mp9c-*.lock` karena run sempat terhenti paksa:

```powershell
Remove-Item -Force D:\mp-import-l1\.mp9c-*.lock
```

- [ ] **Kembalikan Windows Antivirus (hanya jika kamu sempat mengubahnya di Langkah 3 karena `EBUSY` / `EACCES`):**
  - Pastikan **Real-time protection** di Windows Security sudah kembali **On** (jika sempat dijeda).
  - **Hanya jika kamu sempat menambahkan pengecualian untuk `D:\mp-import-l1` di Langkah 3**, cabut kembali pengecualian itu lewat UI Windows Security atau PowerShell Admin:

```powershell
Remove-MpPreference -ExclusionPath "D:\mp-import-l1"
```

  - Lalu cek di **PowerShell Administrator** (atau lewat UI *Windows Security → Exclusions*) bahwa tidak ada pengecualian uji L1 yang tersisa:

```powershell
Get-MpPreference | Select-Object -ExpandProperty ExclusionPath
```

- [ ] *(Opsional setelah selesai dan sudah tidak dipakai lagi)* Pindah ke folder repo utama (`<FOLDER-REPO>`) lalu hapus worktree khusus L1:

```powershell
Set-Location "<FOLDER-REPO>"
```

```powershell
git worktree remove D:\mind-place-l1-qual
```

- [ ] Buka [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md), isi angkanya (tanpa nama berkas bermuatan identitas, tanpa jalur pribadi, tanpa judul/isi obrolan/email/PIN), pastikan butir `Get-MpPreference` tercentang, lalu kirimkan kembali ke sesi agen.

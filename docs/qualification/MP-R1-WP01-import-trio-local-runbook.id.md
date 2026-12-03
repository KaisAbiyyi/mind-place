# MP-R1-WP01 · Import trio — runbook lokal (Bahasa Indonesia, mencakup MP-IMPORT-L1)

Dijalankan oleh **owner** di **Windows x64** pada **ekspor asli**, ke arsip atau vault terenkripsi **sementara**. Agen tidak pernah menjalankan ini pada ekspor asli, tidak pernah melihat isi ekspor, dan tidak pernah meminta, melihat, atau menyimpan PIN/kunci vault. Sampai owner melaporkan hasil lewat template bukti terisi, gerbang lokal MP-R1-WP01 (`MP-IMPORT-L1`) berstatus **`NOT_RUN`**.

- **Panduan langkah demi langkah (kotak centang, satu layar per langkah):** [`MP-IMPORT-L1-panduan-owner.id.md`](MP-IMPORT-L1-panduan-owner.id.md)
- **Template bukti bersih bebas isi pribadi:** [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md)
- **English version:** [`MP-R1-WP01-import-trio-local-runbook.md`](MP-R1-WP01-import-trio-local-runbook.md)

---

## Apa yang dibuktikan dan apa yang tidak

- **Membuktikan, untuk ekspor milikmu sendiri:** tata letak ekspor yang terdokumentasi ditemukan, setiap record disimpan sebagai bukti mentah (*raw evidence*) yang byte-nya cocok dengan identitas SHA-256-nya (`raw_hash_mismatch=0` pada mode vault; cocok nama berkas pada mode plaintext lama), hitungan proyeksi cocok, run kedua bersifat idempotent (`already_complete=true`), dan tidak ada yang menyentuh arsip atau vault aslimu.
- **Perbedaan eksekusi mode Vault vs Legacy:**
  - `import_trio_local_vault --vault` (paket `mind-place-index`, fitur `sqlcipher-preview`) menjalankan `VaultCaptureStore::import_authorized_source`, yaitu jalur job impor terenkripsi yang sama dengan yang dipanggil perintah aplikasi desktop `start_import` / `start_import_batch` saat vault owner aktif.
  - `import_trio_local` (paket `mind-place-archive`, atau `import_trio_local_vault` tanpa `--vault`) menjalankan job plaintext legacy `ArchiveStore::import_authorized_source`.
- **Status picker bawaan OS (`G6`) vs UI dialog Impor:**
  - Native selection-grant picker `G6` (`pick_import_source` via `tauri-plugin-dialog`, khusus Rust, tanpa izin dialog di webview) dan routing vault (`inspect_import_source`, `start_import`, `start_import_batch`, `cancel_import`) **sudah mendarat** di `src-tauri/src/import_commands.rs` (PR #228). Perintah backend tidak lagi menolak semua permintaan dengan `E_IMPORT_SELECTION`.
  - **Yang belum ada di `integration/r1-curation` (`afe2045`):** UI dialog frontend **Archive > Import** belum terpasang di cabang ini (menunggu PR #215 `MP-UI2-06` dan PR lanjutan dialog Import; lihat `docs/implementation-plan/2026-11-29-mp-r1-wp01-phase2-vault-import-design.md` §11 dan `docs/ui/evidence/mp-r1-wp01/design-gap-ledger.md`). Selama dialog UI itu belum ada, uji lewat UI aplikasi berstatus **`NOT_RUN`** (`BLOCKED` karena dialog frontend belum tersedia). Jangan memakai tombol lama *"Import legacy archive"* atau *"Import a generic transcript"* sebagai pengganti.
- **Tidak mengklaim impor tanpa kehilangan (*lossless*):** hasil `raw_only` dan `partial` memang diharapkan dan jujur (lihat bagian "Membaca hasil").

---

## Sebelum mulai

1. **Siapkan checkout / worktree khusus yang bersih** pada commit/PR yang hendak dikualifikasi dan catat SHA persisnya: `git rev-parse HEAD`. Jika memakai worktree khusus (misalnya `D:\mind-place-l1-qual`), buat di luar `<FOLDER-EKSPOR-ASLI>` dan di luar folder run `D:\mp-import-l1\`:
   - `git fetch origin`
   - `git worktree add --detach D:\mind-place-l1-qual origin/integration/r1-curation` (atau `<exact-SHA>`)
   - Pastikan `git status` bersih dan jangan menambal kode di worktree lokal supaya uji lulus.
2. **Ekspor asli (pakai ekspor yang sudah disiapkan apa adanya):**
   - **Jangan** edit, buka-lalu-zip-ulang, atau mengubah berkas ekspor asli di `<FOLDER-EKSPOR-ASLI>` (ganti `<FOLDER-EKSPOR-ASLI>` dengan jalur lokal di mesinmu).
   - *(Referensi opsional bila perlu mengunduh ulang di masa depan)*:
     - ChatGPT: Settings → Data controls → Export data (`.zip` via email).
     - Gemini: Google Takeout → "My Activity", hanya Gemini Apps (`.zip`).
     - Claude.ai: Settings → Privacy → Export data (`.zip` via email). Sejak 2026 ekspor bisa datang **terpisah (split)**: `manifest-*.json` plus satu `.zip` per kategori dan part (`conversations-000.zip`, `projects-000.zip`, `memories-000.zip`, `frames-000.zip`, `claude_code_cloud-000.zip`, `light_metadata-000.zip`). Di CLI harness, jalankan sekali untuk tiap `conversations-NNN.zip` dan sekali untuk tiap `projects-NNN.zip` (masing-masing ke direktori run baru); kategori lain bukan member impor. Catatan: di aplikasi desktop (`choose_members`), sumber berisi proyek saja (`projects-000.zip` atau `projects.json` saja) ditolak dengan `E_IMPORT_NO_MEMBERS`, sedangkan folder gabungan atau batch yang berisi obrolan berhasil. Ekspor memori Markdown (`claude-memory-*.zip`) bukan ekspor akun lengkap.
3. **Taruh ekspor di luar repo dan di luar OneDrive** di `<FOLDER-EKSPOR-ASLI>` (misalnya `D:\mp-import-l1\exports\`, atau folder lokal non-OneDrive lain milikmu). Pastikan `<FOLDER-EKSPOR-ASLI>` maupun folder run `D:\mp-import-l1` **bukan** folder OneDrive / *reparse point* (`(Get-Item "<FOLDER-EKSPOR-ASLI>").Attributes` tidak mencantumkan `ReparsePoint`), dan buat folder induk run sementara lebih dulu (`New-Item -ItemType Directory -Force -Path D:\mp-import-l1`).
   - **Catatan spasi pada nama folder:** jika `<FOLDER-EKSPOR-ASLI>` mengandung spasi, selalu apit jalur dengan tanda kutip `"..."` pada setiap perintah PowerShell.
   - Jangan meletakkan folder `run-*` di dalam `<FOLDER-EKSPOR-ASLI>`, di dalam repo, atau di dalam folder data Mind Place asli.
4. **Pilih nama direktori run baru** untuk setiap eksekusi di dalam `D:\mp-import-l1\`, misalnya `D:\mp-import-l1\run-chatgpt-vault-1`. Harness menolak direktori yang tidak kosong, berada di dalam ekspor, atau berada di dalam direktori data Mind Place asli, dan akan gagal dengan `Os { code: 2, NotFound }` bila folder induk (`D:\mp-import-l1`) belum dibuat.
5. **Windows Antivirus (hanya kondisional):** **Antivirus tidak dimatikan total dalam keadaan apa pun.** Jangan tambahkan pengecualian pada `<FOLDER-EKSPOR-ASLI>` (data pribadi asli) maupun folder `target` Rust. Hanya jika sebuah run gagal dengan *sharing violation* (`EBUSY` / `EACCES`), kamu boleh mengecualikan atau menjeda sebentar pemindaian pada **`D:\mp-import-l1`** saja, lalu mencabutnya kembali di akhir (cek dengan `Get-MpPreference`) dan mencatat status AV di template bukti. Lihat tutorialnya di [`MP-IMPORT-L1-panduan-owner.id.md`](MP-IMPORT-L1-panduan-owner.id.md).

---

## Urutan menjalankan (satu provider per waktu)

### 1. Build harness mode vault (Fase 2, direkomendasikan)

```powershell
cargo build --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault
```

*(Build pertama mengompilasi SQLCipher dan vendored OpenSSL; bisa memakan waktu sekitar 5–12 menit.)*

### 2. Jalankan mode vault berurutan (`ChatGPT` → `Gemini` → `Claude` → `Folder ekstrak`)

Ganti `<FOLDER-EKSPOR-ASLI>` dan `<nama-file-...>` sesuai lokasi serta nama berkas di mesinmu:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault chatgpt "<FOLDER-EKSPOR-ASLI>\<nama-file-chatgpt>.zip" D:\mp-import-l1\run-chatgpt-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault gemini "<FOLDER-EKSPOR-ASLI>\<nama-file-gemini>.zip" D:\mp-import-l1\run-gemini-vault-1
```

Untuk **Claude gabungan** (satu `.zip`):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude "<FOLDER-EKSPOR-ASLI>\<nama-file-claude>.zip" D:\mp-import-l1\run-claude-vault-1
```

Untuk **Claude split export** (jalankan terpisah untuk `conversations-NNN.zip` dan `projects-NNN.zip`, masing-masing ke folder `run-*` baru):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude "<FOLDER-EKSPOR-ASLI>\conversations-000.zip" D:\mp-import-l1\run-claude-conv-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude "<FOLDER-EKSPOR-ASLI>\projects-000.zip" D:\mp-import-l1\run-claude-proj-vault-1
```

Ulangi minimal **satu provider** dengan **folder hasil ekstrak** (ekstrak ke `D:\mp-import-l1\extracted-test\` agar `.zip` asli di `<FOLDER-EKSPOR-ASLI>` tetap utuh) ke folder run baru untuk memastikan sumber folder berperilaku sama:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\extracted-test\claude D:\mp-import-l1\run-claude-folder-vault-1
```

Harness vault bernama `import_trio_local_vault` di `mind-place-index` (butuh `--features sqlcipher-preview` dan `--vault`); harness plaintext di bawah bernama `import_trio_local` di `mind-place-archive` (menolak `--vault`). Keduanya memiliki nama berbeda karena example seluruh crate workspace dibangun ke folder `target\release\examples\` yang sama.

### 3. Mode plaintext legacy (opsional, referensi Fase 1, tanpa `--vault`)

```powershell
cargo build --release -p mind-place-archive --example import_trio_local
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- claude "<FOLDER-EKSPOR-ASLI>\<nama-file-claude>.zip" D:\mp-import-l1\run-claude-legacy-1
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- chatgpt "<FOLDER-EKSPOR-ASLI>\<nama-file-chatgpt>.zip" D:\mp-import-l1\run-chatgpt-legacy-1
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- gemini "<FOLDER-EKSPOR-ASLI>\<nama-file-gemini>.zip" D:\mp-import-l1\run-gemini-legacy-1
```

Setiap harness hanya mencetak angka, nama member ekspor (mis. `conversations.json`), kategori alasan/peringatan bebas konten, dan `RESULT=PASS`, `BLOCKED`, atau `FAIL`. Tidak pernah mencetak judul, teks pesan, pengidentifikasi pribadi, atau nama berkas lain.

---

## Membaca hasil

| Baris | Mode | Yang Diharapkan |
| --- | --- | --- |
| `candidate_members` | Keduanya | **ChatGPT:** `conversations.json` (atau pecahan `conversations-NNN.json`). **Gemini:** berkas `.html` dengan komponen jalur yang mengandung kata `gemini` (tidak peka huruf besar/kecil, mis. `Takeout/My Activity/Gemini Apps/MyActivity.html` atau nama terlokalisasi selama ada `gemini`). **Claude:** `conversations.json`, `conversations-NNN.json`, `projects.json`, atau pada split export berkas `projects/<id>.json` (jenis `ClaudeProjectFile`, satu proyek per berkas, selalu `raw-only`; folder `projects` harus di root sumber atau di bawah maksimal 1 folder pembungkus, dan leluhurnya bukan `memories`, `frames`, `artifacts`, `claude_code_cloud`, atau `light_metadata`; batas `1000` member per job, melebihi itu gagal dengan `E_MEMBERS`); **tidak pernah** `user.json`, `users.json`, `login_history.json`, atau apa pun di bawah `memories/`, `frames/`, `artifacts/`, `claude_code_cloud/`, atau `light_metadata/`. `RESULT=BLOCKED` berarti tidak ada kandidat ditemukan: catat hanya nama struktur folder (tanpa isi atau nama file bermuatan identitas) lalu laporkan. |
| `run=1` | Vault (`--vault`) | `already_complete=false resumed=false ... scanned = projected + raw_only + rejected + source_removed`, `index_sync=Synced`. `rejected` harus `0` atau sangat kecil; `source_removed` harus `0` pada run kosong baru. |
| `run=1` | Legacy | `already_complete=false ... scanned = imported + deduplicated + raw_only + rejected`. `rejected` harus `0` atau sangat kecil. |
| `run=2` | Keduanya | `already_complete=true`, nol tambahan baru, angka `scanned` / `projected` (atau `imported`) / `raw_bytes_preserved` sama persis: run ulang bersifat idempotent. |
| `member_receipt` | Legacy saja | `unpreserved_bytes` kecil (bingkai array JSON, spasi, kerangka halaman Takeout). Nilai besar berarti record tidak ditemukan di tempat yang diharapkan: laporkan. *(Mode `--vault` tidak mencetak `member_receipt`.)* |
| `vault_objects` / `index_stats` | Vault saja | `raw_hash_mismatch=0`, `evidence_mismatch=0`, dan `archive_mismatch=0` semuanya harus `0`. `vault_conversations` sama dengan objek `archive` (≤ `projected`). `index_stats` melaporkan `sources`, `revisions`, `chunks`. |
| `raw_blobs` | Legacy saja | `raw_blobs_hash_mismatch=0` harus `0`. |
| `raw_only_or_rejected_reasons` | Keduanya | Mode vault mencetak `(from encrypted dispositions):`; mode legacy mencetak `(first N listed, M omitted):`. Proyek Claude selalu `raw-only`; obrolan Claude yang tautan induknya bercabang selalu `raw-only` secara desain. DAG ChatGPT bercabang tanpa `current_node` atau gagal aturan DAG tetap `raw-only` secara desain. |
| `Inconsistent ChatGPT DAG (rules: …)` | Keduanya | Menyebut setiap kode aturan struktur yang dilanggar (bebas konten): `node-key-mismatch`, `parent-missing`, `no-root`, `multiple-roots`, `child-missing`, `child-parent-mismatch`, `child-listed-twice`, `child-not-listed` (juga saat node tidak punya field `children`), `unreachable-or-cyclic`. `unreachable-or-cyclic` adalah kode akibat (muncul juga jika node tercantum dua kali, dan selalu bersama `no-root`); kode lain menyebut penyebabnya. Bukti mentah tetap disimpan. Laporkan baris kode tersebut. Ekspor di mana **tidak ada** node yang mencantumkan `children` (bentuk ChatGPT 2026) tetap **diproyeksikan** jika tidak ada pelanggaran lain dan tautan `parent` membentuk satu pohon tanpa siklus; peringatan `Export nodes list no children; branch structure was derived from parent links` wajar muncul pada sebagian besar/semua obrolan ChatGPT 2026 (catat jumlahnya). Ekspor campuran (sebagian mencantumkan `children`, sebagian tidak) tetap `raw-only`. `ChatGPT conversation mapping repeats a node key` berarti kunci node ganda (`raw-only`). Percakapan linear tanpa `current_node` yang valid menjadi `partial`. |
| `completeness` | Keduanya | Kartu Gemini Takeout selalu `partial` secara desain. Ekspor Claude tanpa tautan induk, atau dengan blok `thinking`/`tool_use`, atau yang induk pertamanya hilang dari ekspor berstatus `partial` secara desain (tidak ada yang dikarang). |
| `gemini_unread_time_line_shapes` | Keduanya (`gemini`) | Bentuk tersamarkan (*masked shapes*) dari baris mirip-waktu pada kartu Gemini yang gagal terbaca (hanya pola yang muncul `>= 3` kali dicetak satu per satu; di bawah itu dilipat ke `other`). Salin baris pola tersamarkan yang berulang bila ada. |
| `lock_sentinels_removed=2` | Vault saja | Menandakan harness menghapus kedua sentinel kosong `.mp9c-<hash>.privacy.lock` dan `.mp9c-<hash>.import-jobs.lock` di samping direktori run saat keluar. |
| error `E_PROVIDER_MISMATCH` | Keduanya | Ekspor milik provider lain (ChatGPT dan Claude sama-sama memakai `conversations.json`). Tidak ada yang diterbitkan; jalankan ulang dengan provider yang benar ke direktori run **baru** yang kosong. Jika yakin provider benar, laporkan: tata letak berbeda dari yang terdokumentasi. |

---

## Uji lewat UI aplikasi (terpisah dari CLI harness, khusus owner)

Untuk pengujian UI app (`Archive > Import` dialog, picker `G6`, penolakan OneDrive/jaringan, pengetikan PIN oleh owner sendiri, `Lock` vault di tengah impor, dan otorisasi kedaluwarsa `E_IMPORT_AUTH_EXPIRED` + lanjut ulang), ikuti **Langkah 10** di [`MP-IMPORT-L1-panduan-owner.id.md`](MP-IMPORT-L1-panduan-owner.id.md). Pada `integration/r1-curation` (`afe2045`), bagian UI app masih **`NOT_RUN` / `BLOCKED`** sampai PR dialog UI frontend mendarat.

---

## Laporkan kembali

Isi [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md) dan tempelkan **hanya** template tersebut (beserta baris kategori bebas-konten jika perlu). Jangan melampirkan ekspor asli, direktori run, jalur pribadi, judul obrolan, isi pesan, alamat email, atau nama berkas yang memuat identitas.

Jika ingin membagikan struktur berkas untuk debug bug parser, jalankan sanitizer terlebih dahulu dan periksa sendiri blok `RESIDUAL METADATA` di layar maupun laporan JSON sebelum membagikan apa pun:

```powershell
node scripts/import-sanitizer/cli.mjs --input "<FOLDER-EKSPOR-ASLI>\<nama-file-claude>.zip" --output D:\mp-import-l1\sanitized-claude.zip --report D:\mp-import-l1\sanitized-claude-report.json
```

*(Catatan: untuk split export `projects-000.zip`, daftar struktural sanitizer belum memasukkan folder `projects/`, sehingga jalur `projects/<id>.json` dipseudonimkan — tinjau isi report sebelum dibagikan.)*

---

## Bersih-bersih & Jika ada yang gagal

- Hapus seluruh `D:\mp-import-l1\run-*` (dan folder ekstrak uji jika dibuat) setelah selesai: `Remove-Item -Recurse -Force D:\mp-import-l1\run-*`. Mode plaintext menyimpan salinan utuh obrolan; mode vault mengenkripsinya dengan kunci yang terbungkus akun Windows di folder run tersebut, sehingga perlakuan kebersihannya sama. Jika run vault terhenti mendadak sebelum mencetak `lock_sentinels_removed=2`, hapus juga sisa `D:\mp-import-l1\.mp9c-*.lock`.
- Hanya jika sempat menambahkan pengecualian untuk `D:\mp-import-l1` atau menjeda *Real-time protection* karena `EBUSY` / `EACCES`: cabut pengecualian `D:\mp-import-l1`, cek `Get-MpPreference` agar tidak ada pengecualian tersisa, dan pastikan **Real-time protection** kembali **On**.
- Jika ada yang gagal, kirimkan baris error bebas-konten (dan, bila perlu, hasil sanitizer yang sudah kamu tinjau) ke unit perbaikan cloud. Jangan menambal checkout lokal agar run terlihat lulus.

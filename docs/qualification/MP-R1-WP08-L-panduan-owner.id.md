# Panduan L untuk Owner: Uji Manual Remote Gateway dengan Claude dan Gemini (`MP-R1-WP08` / MP-ADR-018)

Panduan ini untuk gate **L** di MP-ADR-018 ("Gates and evidence", bagian L). Kamu menjalankannya sendiri dengan tangan, di **Windows x64**, pada **arsip sementara** yang terpisah dari arsip aslimu.

- **Status:** **LULUS** (keputusan owner, 2026-12-06) pada `22a0e3b`. Hasil, temuan, dan catatan untuk WP berikutnya: [`MP-R1-WP08-L-hasil.md`](MP-R1-WP08-L-hasil.md).
- **Urutan gate:** C (uji sintetis) → IR (review independen pada SHA yang lulus C) → **L (panduan ini)**. Jalankan L hanya pada SHA yang sudah lulus C dan sudah direview IR. Gate yang satu tidak menggantikan gate yang lain, dan CI hosted tidak pernah menggantikan L.
- **Dua sel wajib (D4):** **Claude** dan **aplikasi Gemini**. Kalau salah satu diblokir oleh Anthropic atau Google (paket, wilayah, fitur, perilaku protokol), tulis `PROVIDER_BLOCKED` beserta buktinya. Sel itu tidak boleh ditandai PASS, dihapus, atau diganti klien lain tanpa keputusan owner.
- **Aturan agen (D7):** agen tidak pernah membuka, mengendalikan, atau masuk ke claude.ai, Gemini, Tailscale, atau akun apa pun. Semua langkah di bawah dilakukan oleh kamu sendiri. Agen tidak pernah meminta atau menyimpan PIN, secret, atau nama tailnet.
- **Template bukti:** setelah selesai, salin dan isi [`MP-R1-WP08-L-template-bukti.md`](MP-R1-WP08-L-template-bukti.md). Ringkasan bahasa Inggris: [`MP-R1-WP08-L-runbook.md`](MP-R1-WP08-L-runbook.md).

> **Privasi wajib.** Di bukti, **jangan** tulis nama mesin, nama tailnet, alamat `*.ts.net`, App ID, secret, PIN, email, nama akun, isi obrolan, atau path pribadi. Alamat kembali (*redirect URI*) milik Claude atau Google **boleh** ditulis, karena itu alamat publik vendor dan diperlukan untuk risiko (d).

---

## Peta Urutan Kerja

- [ ] **Langkah 1:** Prasyarat Tailscale dan akun (sekali saja)
- [ ] **Langkah 2:** Worktree khusus pada SHA yang diuji
- [ ] **Langkah 3:** Jalankan app dengan **arsip sementara** dan isi satu obrolan uji
- [ ] **Langkah 4:** Buka antarmuka baru, nyalakan berbagi, periksa kesiapan Tailscale
- [ ] **Langkah 5:** Mulai akses jarak jauh, lalu **cek Host dulu** (harus bukan `421`)
- [ ] **Langkah 6:** Sel **Claude**
- [ ] **Langkah 7:** Sel **aplikasi Gemini**
- [ ] **Langkah 8:** *(Opsional)* Uji penutupan paksa (T14)
- [ ] **Langkah 9:** Bersih-bersih, lalu kirim template bukti

---

## Langkah 1 · Prasyarat (sekali saja)

- [ ] **Tailscale untuk Windows** terpasang di lokasi standar (`C:\Program Files\Tailscale\tailscale.exe`), dari situs resmi Tailscale. Mind Place **hanya** memakai berkas di lokasi itu. Ia tidak mencari di `PATH` dan tidak mengunduh apa pun.
- [ ] Tailscale **terhubung** dan **sudah masuk** (ikon tray menunjukkan *Connected*).
- [ ] Di **konsol admin Tailscale** (kamu sendiri yang membukanya):
  - [ ] **MagicDNS** menyala.
  - [ ] **HTTPS Certificates** menyala.
  - [ ] **Funnel** diizinkan untuk perangkat ini di aturan akses (atribut `funnel` di policy).
- [ ] Tidak ada Funnel lain yang sedang memakai port publik `443` di komputer ini. Kalau ada, Mind Place tidak akan menyentuhnya dan menolak mulai.
- [ ] Akun **Claude** dengan fitur *custom connector* (konektor MCP buatan sendiri).
- [ ] Akun **Gemini** yang menampilkan fitur konektor MCP. Ini adalah **pernyataan owner** (risiko (c)), bukan fakta terverifikasi.

Catatan: Mind Place membaca nama `*.ts.net` dari Tailscale saat berjalan. Nama itu tidak disimpan. Alamat publiknya memperlihatkan nama tailnet-mu kepada siapa pun yang mengetahuinya. Itu sebabnya ada persetujuan setiap kali mulai.

---

## Langkah 2 · Worktree Khusus pada SHA yang Diuji

- [ ] Dari checkout repo utama (`<FOLDER-REPO>`), ambil pembaruan:

```powershell
git fetch origin
```

- [ ] Buat worktree baca-saja pada SHA yang lulus C dan IR (ganti `<SHA>`):

```powershell
git worktree add --detach D:\mind-place-wp08-l <SHA>
```

```powershell
Set-Location D:\mind-place-wp08-l
```

- [ ] Catat SHA persis dan pastikan bersih:

```powershell
git rev-parse HEAD
```

```powershell
git status
```

---

## Langkah 3 · Jalankan App dengan Arsip Sementara

Mind Place memakai folder data dari variabel `MIND_PLACE_DATA_DIR` jika diisi (harus path absolut). Pakai folder **baru dan kosong**, supaya arsip aslimu tidak tersentuh.

- [ ] Buat folder induk:

```powershell
New-Item -ItemType Directory -Force D:\mp-wp08-l
```

- [ ] Arahkan app ke folder data sementara **untuk jendela PowerShell ini saja**:

```powershell
$env:MIND_PLACE_DATA_DIR = 'D:\mp-wp08-l\data-1'
```

- [ ] Pasang dependensi dan jalankan app dari sumber:

```powershell
npm ci
```

```powershell
npm run dev
```

> **Kompilasi pertama juga bagian dari uji.** Bagian desktop gateway (`src-tauri`) belum pernah dikompilasi oleh agen maupun CI Draft. Kalau `npm run dev` gagal dikompilasi, hentikan di sini. Tulis `FAIL` di bagian "Kompilasi" pada template, lalu salin **hanya** baris `error[E....]` beserta nama berkas dan nomor barisnya (tanpa path pribadi). Itu dikirim ke unit perbaikan cloud.

- [ ] App terbuka dalam keadaan terkunci. Buat vault baru dengan **PIN uji** yang kamu ketik sendiri (bukan PIN arsip aslimu).
- [ ] Masukkan **satu obrolan uji** ke arsip sementara ini dengan cara yang biasa kamu pakai (pada SHA ini belum ada layar impor arsip di antarmuka baru; pakai ekspor ChatGPT kecil buatanmu sendiri lewat cara impor yang sudah kamu kenal, atau minta agen menyiapkannya). Obrolan itu hanya berisi frasa uji buatanmu, misalnya `kata uji wp08: jeruk-biru-42`. **Jangan memakai obrolan asli.**

---

## Langkah 4 · Antarmuka Baru, Berbagi, dan Kesiapan Tailscale

Kontrol remote gateway hanya ada di antarmuka baru.

> **Pembaruan MP-UI2-12 (soft cutover).** Pada build yang sudah memuat MP-UI2-12, antarmuka baru menjadi **bawaan**: tidak perlu lagi mengaktifkan apa pun lewat DevTools atau `localStorage`. Bug muat ulang juga sudah diperbaiki: menekan **Ctrl+R** saat app terbuka kuncinya sekarang mengunci app dengan aman lalu menampilkan layar kunci, dan PIN yang benar diterima seperti biasa. Sejak *hard cutover* MP-UI2-12, antarmuka lama sudah dihapus: antarmuka baru adalah satu-satunya antarmuka.
>
> Langkah di bawah ini **hanya** berlaku kalau kamu menguji SHA lama yang **belum** memuat MP-UI2-12.

- [ ] *(Hanya SHA sebelum MP-UI2-12.)* Kalau app masih memakai antarmuka lama, buka DevTools (klik kanan > *Inspect*, hanya ada di build `npm run dev`). Di tab *Console*, jalankan baris berikut, lalu tekan **Kunci** dan buka kunci lagi. **Jangan** muat ulang (Ctrl+R): pada SHA lama, halaman yang dimuat ulang saat app masih terbuka kuncinya akan menolak PIN yang benar ("Mind Place could not unlock"). Kalau itu terjadi, tutup app sepenuhnya lalu jalankan lagi. Untuk mengetik di Console, ketik dulu `allow pasting` kalau Chrome DevTools memblokir tempel:

```text
localStorage.setItem("mind_place.ui2.shell.preview", "enabled")
```

- [ ] Buka **Koneksi**. Di kartu "Izinkan aplikasi AI membaca memorimu", nyalakan **Berbagi**.
- [ ] Buka bagian lipat **"Lanjutan: izinkan Claude dan Gemini menjangkau memorimu"**.
- [ ] Tekan **Periksa lagi**. Harus muncul tag **Siap**. Kalau muncul **Perlu disiapkan**, ikuti kalimat di bawahnya (misalnya MagicDNS mati, HTTPS mati, Funnel tidak diizinkan, port dipakai), lalu periksa lagi. Catat kalimatnya di template kalau ada yang perlu diperbaiki.

---

## Langkah 5 · Mulai Akses Jarak Jauh, lalu Cek Host Dulu

- [ ] Nyalakan sakelar **"Saya paham komputerku punya alamat web publik selama ini aktif."**, lalu tekan **Mulai akses jarak jauh**.
- [ ] Teks status harus berubah menjadi **"Akses jarak jauh aktif."**

**Cek Host (wajib, sebelum Claude atau Gemini).** Gateway hanya menerima permintaan yang header `Host`-nya sama dengan nama `*.ts.net`. Dokumentasi Tailscale tidak menyatakan apakah Funnel meneruskan header `Host` asli. Kalau Funnel mengubahnya, **setiap** permintaan akan mendapat `421` dan kedua sel tidak mungkin lulus.

- [ ] Tambahkan aplikasi dulu (Langkah 6 bagian A) supaya alamat server tampil, atau pakai alamat yang tampil setelah mulai. Ambil bagian host saja: `<NAMA-MESIN>.<TAILNET>.ts.net`.
- [ ] Dari **perangkat di luar tailnet** (misalnya HP dengan Tailscale dimatikan, memakai data seluler), buka di browser:

```text
https://<NAMA-MESIN>.<TAILNET>.ts.net/.well-known/oauth-protected-resource
```

- [ ] Hasil yang benar: teks JSON berisi `"resource"` yang berakhiran `/mcp`. Catat `200` di template.
- [ ] Kalau muncul `421` atau halaman kosong dengan *Misdirected Request*: catat `421`, **hentikan uji**, dan laporkan. Itu temuan produk untuk unit perbaikan cloud, bukan kegagalan Claude atau Gemini.
- [ ] Kalau halaman tidak terbuka sama sekali (DNS atau koneksi gagal), catat `tidak terjangkau`. Periksa lagi Funnel di konsol admin.

> Alamat ini **jangan** ditulis di template. Tulis hanya kode hasilnya.

---

## Langkah 6 · Sel Claude

Kerjakan berurutan. **Catat fakta teknis (C) sebelum mencabut akses (E)**, karena fakta itu dihapus saat aplikasi dicabut.

### A. Tambah aplikasi

- [ ] Di "Tambah aplikasi web", pilih **Claude**, isi nama (misalnya `Claude uji`), biarkan **"Masuk tanpa rahasia" mati**, lalu tekan **Buat akses masuk**.
- [ ] Kotak hijau "Salin kuncimu sekarang" menampilkan **Alamat server**, **ID aplikasi**, dan **Rahasia**. Salin ketiganya dengan tombol **Salin**. Rahasia hanya tampil sekali.
- [ ] Di baris aplikasi, tekan **Pilih obrolan** dan izinkan **hanya** obrolan uji. Tag harus berubah menjadi "Bisa membaca 1 obrolan". Tanpa ini aplikasi tidak bisa membaca apa pun (default tolak).

### B. Hubungkan

- [ ] Di Claude (kamu sendiri yang masuk), buka pengaturan **Connectors** dan tambahkan *custom connector*. Isi URL dengan **Alamat server**. Di pengaturan lanjutan OAuth, isi **Client ID** dengan ID aplikasi dan **Client Secret** dengan Rahasia.
- [ ] Tekan *Connect*. Browser membuka halaman gateway yang menunggu.
- [ ] Di Mind Place muncul pemberitahuan kuning "Claude uji menunggu izinmu". Tekan **Tinjau**, lalu **Izinkan** pada baris di "Menunggu keputusanmu".
- [ ] Claude harus menyatakan konektor terhubung. Catat **connect: PASS/FAIL**.

**Kalau gagal di sini** (misalnya Claude menolak secret atau berhenti setelah mengizinkan): buka "Seperti apa proses masuk terakhir" dan catat faktanya (bagian C). Lalu, **hanya jika kamu memutuskannya** (risiko (f)), coba sekali lagi dengan aplikasi baru yang **"Masuk tanpa rahasia" menyala** dan isi hanya Client ID di Claude. Catat mode mana yang berhasil. Mode tanpa rahasia bergantung sepenuhnya pada izin yang kamu berikan di Mind Place. Kamu boleh menolak mode itu; sel Claude lalu dilaporkan sesuai D4.

### C. Catat fakta teknis

- [ ] Buka **"Seperti apa proses masuk terakhir"** (paling bawah, tertutup secara bawaan). Untuk aplikasi Claude, catat:
  - alamat kembali (*redirect URI*);
  - menyebut Mind Place saat meminta (`resource` di `/authorize`): Ya / Tidak / Belum terlihat;
  - kembali mengambil kuncinya (`/token` dipanggil): Ya / Tidak;
  - permintaan kuncinya ditolak: Ya / Tidak (Ya berarti aplikasi sudah sampai `/token` tetapi rahasia atau caranya ditolak; itu risiko (f), bukan risiko (b));
  - cara membuktikan dirinya: `client_secret_basic` / `client_secret_post` / `none`;
  - menyebut Mind Place saat mengambil kunci (`resource` di `/token`): Ya / Tidak / Belum terlihat;
  - memperbarui proses masuk (refresh): Ya / Belum terlihat.
- [ ] Fakta ini diperbarui sendiri tiap beberapa detik selama akses jarak jauh aktif. Bagian yang sedang kamu buka tetap terbuka.

### D. Panggilan baca

- [ ] Di chat baru Claude, minta: *"Pakai Mind Place untuk mencari jeruk-biru-42."*
- [ ] Hasil yang benar: Claude menemukan obrolan uji. Catat **read: PASS** dan "frasa uji ditemukan: ya". **Jangan** salin isi jawabannya.
- [ ] *(Opsional, menguji D5 read-only)* Minta Claude mengubah atau menulis sesuatu ke Mind Place. Harus ditolak atau tidak ada alat tulis.

### E. Cabut, lalu panggilan berikutnya harus ditolak

- [ ] Di "Aplikasi web dengan akses", tekan **Cabut akses** pada Claude uji, lalu konfirmasi.
- [ ] Minta Claude mencari frasa uji lagi. Harus gagal atau meminta masuk ulang. Catat **revoke→refused**.

### F. Kunci, lalu panggilan berikutnya harus ditolak; hubungkan ulang setelah buka kunci

- [ ] Tambahkan aplikasi Claude baru (A), izinkan obrolan uji, hubungkan (B), dan pastikan panggilan baca berhasil (D). Catat ulang fakta (C) jika berbeda.
- [ ] Tekan **Kunci** di Mind Place. Akses jarak jauh ikut berhenti.
- [ ] Minta Claude mencari lagi. Harus gagal. Catat **lock→refused**.
- [ ] Buka kunci, nyalakan **Berbagi**, nyalakan lagi sakelar persetujuan, lalu **Mulai akses jarak jauh**. Persetujuan memang diminta ulang setiap kali.
- [ ] Minta Claude mencari lagi. Claude harus meminta masuk ulang. Izinkan di Mind Place. Panggilan baca harus berhasil lagi. Catat **reconnect after unlock**.

---

## Langkah 7 · Sel Aplikasi Gemini

Sama seperti Langkah 6, dengan perbedaan berikut:

- [ ] Di "Tambah aplikasi web", pilih **Gemini**.
- [ ] **Catatan (2026-12-06):** di run L pertama, Gemini berhenti di "Verify the URL and try again" karena metadata tidak punya `registration_endpoint`. Sejak SHA dengan amandemen D2, metadata menampilkan `registration_endpoint` yang **selalu menolak**. Isi tetap Client ID dan Client secret di *Additional settings*. Kalau Gemini masih menolak URL, catat pesan persisnya sebagai bukti risiko (a).
- [ ] Di pengaturan konektor MCP aplikasi Gemini, pilih opsi **Pre-registered** (client ID dan secret statis), lalu isi alamat server, ID aplikasi, dan rahasia. Kalau aplikasi Gemini **hanya** menawarkan pendaftaran otomatis (DCR) dan tidak bisa memakai client ID statis, hentikan sel ini dan catat `PROVIDER_BLOCKED` dengan bukti berupa nama opsi yang tersedia, tanpa data akun (risiko (a)). Fallback DCR hanya dibangun jika owner menyetujuinya setelah uji ini.
- [ ] **Risiko (b): penting.** Setelah kamu menekan **Izinkan**, buka fakta teknis. Kalau "kembali mengambil kuncinya" tetap **Tidak**, berarti aplikasi Gemini berhenti setelah callback dan tidak pernah memanggil `/token`. Catat `PROVIDER_BLOCKED` dengan bukti ini. **Jangan** mencari jalan pintas. Kalau `/token` **Ya** tetapi "permintaan kuncinya ditolak" juga **Ya**, itu bukan risiko (b) melainkan risiko (f) (rahasia atau cara ditolak).
- [ ] **Risiko (d):** catat alamat kembali yang dipakai Gemini persis seperti tampil. Setelah itu implementasi akan mengusulkan penyempitan aturan `/r/*` ke alamat tersebut. Keputusannya ada di owner.
- [ ] Gemini tidak memutar *refresh token* untuk klien rahasia (T8). "Memperbarui proses masuk" boleh `Belum terlihat` dalam uji singkat.

---

## Langkah 8 · *(Opsional)* Uji Penutupan Paksa (T14)

- [ ] Saat akses jarak jauh aktif, tutup paksa Mind Place lewat Task Manager (*End task* pada `mind-place.exe`).
- [ ] Dalam beberapa detik, jalankan:

```powershell
& "$env:ProgramFiles\Tailscale\tailscale.exe" funnel status
```

- [ ] Hasil yang diharapkan: tidak ada entri Funnel untuk `443` yang mengarah ke `127.0.0.1:43732`. Kalau masih ada, jalankan lagi `npm run dev` dan buka app. Saat mulai, app menyapu entri yang tertinggal. Lalu cek lagi. Catat apakah entri hilang **sendiri** atau **setelah app dibuka lagi**. Dokumentasi Tailscale tidak menyatakan apakah proses foreground yang dimatikan menghapus entrinya. Mind Place menghapus entrinya dengan bentuk yang didokumentasikan (`funnel --https=443 <target> off`), lalu mencoba lagi tanpa target bila gagal.
- [ ] Output `funnel status` memuat nama tailnet-mu. **Jangan** tempel outputnya di template. Tulis hanya `kosong` atau `masih ada`.

---

## Langkah 9 · Bersih-bersih

- [ ] Tekan **Hentikan akses jarak jauh**, lalu matikan **Berbagi**.
- [ ] Cabut kedua aplikasi di Mind Place, dan hapus konektor uji di Claude serta di aplikasi Gemini.
- [ ] Pastikan tidak ada entri Funnel tersisa:

```powershell
& "$env:ProgramFiles\Tailscale\tailscale.exe" funnel status
```

- [ ] Tutup app, lalu hapus arsip sementara:

```powershell
Remove-Item -Recurse -Force D:\mp-wp08-l
```

- [ ] Hapus variabel lingkungan dari sesi ini (atau tutup jendela PowerShell-nya):

```powershell
Remove-Item Env:MIND_PLACE_DATA_DIR
```

- [ ] Kembali ke checkout repo utama, lalu lepas worktree uji:

```powershell
git worktree remove D:\mind-place-wp08-l
```

- [ ] Isi [`MP-R1-WP08-L-template-bukti.md`](MP-R1-WP08-L-template-bukti.md) dan kirim kembali.

---

## Arti Hasil per Sel

| Hasil | Kapan dipakai |
| --- | --- |
| `PASS` | connect, read, revoke→refused, lock→refused, dan reconnect semuanya sesuai harapan, dan fakta `/token` serta alamat kembali tercatat. |
| `PARTIAL` | Sebagian langkah lulus, sebagian tidak dijalankan (`NOT_RUN`) karena alasan yang kamu tulis. |
| `FAIL` | Mind Place berperilaku salah: kompilasi gagal, `421` pada cek Host, panggilan setelah cabut atau kunci masih berhasil, persetujuan tidak muncul, atau error di Mind Place. Ini dikirim ke unit perbaikan cloud. |
| `BLOCKED` | Prasyarat di pihakmu belum siap (misalnya Funnel belum diizinkan di policy). |
| `PROVIDER_BLOCKED` | Claude atau Google memblokir: opsi pre-registered tidak ada, `/token` tidak pernah dipanggil, akun tidak memenuhi syarat. Tulis buktinya tanpa data pribadi. |

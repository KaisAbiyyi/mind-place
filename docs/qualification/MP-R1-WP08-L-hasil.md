# Hasil Gate L (`MP-R1-WP08` / MP-ADR-018)

- **Keputusan owner (2026-12-06): `MP-R1-WP08` dan Gate L dinyatakan LULUS.** Kedua sel wajib (D4), **Claude** dan **aplikasi Gemini**, berhasil menjalankan skenario panduan L ([`MP-R1-WP08-L-panduan-owner.id.md`](MP-R1-WP08-L-panduan-owner.id.md)) di Windows x64 dengan arsip sementara.
- **SHA yang diuji terakhir:** `22a0e3b` (cabang lokal `fix/mp-r1-wp08-gemini-state-length`). Basisnya `c3b54b4` (`work/mp-ui2-12/hard-cutover`, di atas `integration/r1-curation` `3ec310d`), ditambah dua perbaikan yang ditemukan saat L (lihat di bawah).
- **Bukti:** tangkapan layar milik owner, disimpan lokal di folder Screenshots owner (29 berkas, 2026-12-06). Tidak di-commit ke repo karena memuat alamat `*.ts.net`, ID aplikasi, dan data akun. Ringkasan di dokumen ini tidak memuat data pribadi.
- **Pencatat:** agen implementasi (Claude Opus 5.5), dari pernyataan owner di sesi. Ini catatan keputusan owner, bukan persetujuan GitHub, dan bukan merge.

## Temuan Selama L dan Perbaikannya

| Temuan | Dampak | Perbaikan | Status |
| --- | --- | --- | --- |
| Aplikasi Gemini mengirim `state` OAuth sekitar 1000 karakter; gateway membatasi 512 | `/authorize` menjawab "This sign-in request was refused."; sel Gemini tidak bisa terhubung | `943c093`: batas `state` menjadi 2048 (sama dengan batas per parameter di transport), plus uji regresi | Lokal, belum push/PR |
| Berkas sesi capture (`capture-ipc-v1.json`) tertinggal setelah app dihentikan paksa (Ctrl+C, End task, crash) | Setiap buka kunci berikutnya gagal dengan "Mind Place could not unlock" sampai berkas dihapus manual | `22a0e3b` (keputusan owner): berkas diambil alih hanya bila valid, milik owner, dan port-nya tidak lagi dijawab oleh pemilik yang hidup; pemilik yang masih hidup tetap ditolak (fail closed). Uji untuk kedua kasus | Lokal, belum push/PR |
| Halaman `/authorize` Gemini sempat "could not be reached" | Akses jarak jauh belum aktif setelah app dimulai ulang (perilaku T11 yang benar) | Tidak perlu perubahan kode | Selesai |

Catatan risiko ADR dari L:

- **(b) Gemini berhenti setelah callback:** tidak terjadi. Sel Gemini terhubung dan panggilan baca berhasil, jadi `/token` dipanggil.
- **(d) alamat kembali Gemini:** bentuk yang dipakai adalah `https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-<id>`. Usulan penyempitan aturan `/r/*` dicatat di bawah; keputusannya ada di owner.

## Catatan untuk WP Berikutnya (`MP-R1-WP09` dan setelahnya)

Dicatat atas permintaan owner. Belum dikerjakan.

1. **Gemini harus terhubung ulang setiap kali Mind Place dikunci.** Sesuai T11, kunci mencabut semua token gateway. Owner mengamati Claude tidak perlu terhubung ulang secara manual setelah kunci, sedangkan aplikasi Gemini meminta proses connect penuh lagi, termasuk izin di Mind Place. Perlu diselidiki: perbedaan perilaku refresh kedua klien setelah token dicabut, dan apakah alur ulang Gemini bisa dibuat lebih ringan **tanpa** melonggarkan T11 (misalnya mempertahankan registrasi, hanya izin yang diminta ulang).
2. **Izin harus diberikan cepat-cepat karena batas waktu Gemini.** Aplikasi Gemini tampaknya punya batas waktu sendiri untuk menunggu jawaban `/authorize` (lebih pendek dari batas gateway 110 detik). Ini perilaku vendor, tetapi akibatnya owner harus buru-buru membuka Mind Place dan menekan **Izinkan**.
3. **Fitur yang diminta owner: notifikasi Windows dengan aksi cepat.** Saat ada permintaan izin baru ("<aplikasi> menunggu izinmu"), tampilkan notifikasi Windows (toast) dengan tombol **Izinkan** dan **Tolak**, supaya izin bisa diberikan tanpa mencari jendela Mind Place. Syarat keamanan yang harus dijaga:
   - aksi terikat persis pada satu permintaan tertunda (klien, alamat kembali, PKCE, resource; T13) dan kedaluwarsa bersama permintaan itu;
   - tidak pernah berlaku saat Mind Place terkunci atau epoch sudah berganti;
   - isi notifikasi hanya nama aplikasi yang diberi owner, tanpa ID, alamat, atau token (T15);
   - UI mengikuti gap protocol (`AGENTS.md`): teks EN dan ID bersama, dicatat di design gap ledger.
4. **Usulan risiko (d):** persempit aturan alamat kembali Gemini dari `/r/*` ke `/r/user_bound_custom-mcp-*`. Keputusan owner.
5. **Perbaikan L harus lewat jalur normal:** `943c093` dan `22a0e3b` perlu dibuka sebagai Draft PR ke `integration/r1-curation`, lulus C pada SHA persisnya, lalu IR, sebelum owner merge.

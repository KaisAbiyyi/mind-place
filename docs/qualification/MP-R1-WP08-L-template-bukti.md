# Template Bukti L (`MP-R1-WP08` / MP-ADR-018)

Salin blok kode di bawah ini, isi dengan hasil dari mesin lokalmu, lalu kirimkan kembali. Panduan langkah demi langkah: [`MP-R1-WP08-L-panduan-owner.id.md`](MP-R1-WP08-L-panduan-owner.id.md).

> **ATURAN PRIVASI WAJIB. BACA SEBELUM MENGIRIM:**
> - **JANGAN** tulis nama mesin, nama tailnet, alamat `*.ts.net`, ID aplikasi, rahasia, PIN, email, nama akun, atau path pribadi.
> - **JANGAN** tempel isi obrolan, jawaban Claude/Gemini, atau output `tailscale ... status` (memuat nama tailnet).
> - Alamat kembali (*redirect URI*) milik vendor (Claude/Google) **boleh** ditulis.
> - Langkah yang tidak dijalankan diisi `NOT_RUN` beserta alasannya.

---

## Template Siap Salin

```text
MP-R1-WP08 L — Laporan Bukti Lokal (Bebas Isi Pribadi)
=======================================================
SHA yang diuji (git rev-parse HEAD): <isi SHA exact>
SHA itu lulus C?                     <ya, PR/run: ... | tidak | tidak tahu>
SHA itu sudah direview IR?           <ya, reviewer & tanggal: ... | belum>
Versi OS:                            Windows <10/11>, <Build/Version>, x64
Versi Tailscale:                     <mis. 1.xx.x> (dari menu Tailscale > About)
Arsip sementara (MIND_PLACE_DATA_DIR dipakai, folder baru): <ya | tidak>

0. KOMPILASI DAN KESIAPAN
-------------------------
- npm run dev terkompilasi:          PASS | FAIL (salin hanya baris error[E....] + berkas:baris)
- Periksa lagi menunjukkan Siap:     PASS | FAIL (kalimat yang tampil: <...>)
- Mulai akses jarak jauh:            PASS | FAIL (pesan yang tampil: <...>)
- Cek Host dari luar tailnet:        200 | 421 | tidak terjangkau | NOT_RUN
  (421 = Funnel tidak meneruskan Host asli → hentikan, laporkan sebagai temuan produk)

1. SEL CLAUDE
-------------
- Mode pendaftaran yang dipakai:     rahasia (confidential) | tanpa rahasia (public, keputusan owner)
- Mode rahasia dicoba dulu?:         <ya, hasil: ... | tidak>
- Connect:                           PASS | FAIL | NOT_RUN
- Fakta teknis (dari "Seperti apa proses masuk terakhir", sebelum dicabut):
  - Alamat kembali (redirect URI):   <mis. https://claude.ai/api/mcp/auth_callback | lain: ...>
  - resource di /authorize:          Ya | Tidak | Belum terlihat
  - /token dipanggil:                Ya | Tidak
  - Permintaan kunci ditolak:        Ya | Tidak (Ya = rahasia/cara ditolak → risiko f, bukan b)
  - Cara membuktikan diri:           client_secret_basic | client_secret_post | none | Belum terlihat
  - resource di /token:              Ya | Tidak | Belum terlihat
  - Refresh terlihat:                Ya | Belum terlihat
- Read (frasa uji ditemukan):        PASS | FAIL | NOT_RUN
- Tulis ditolak (opsional, D5):      PASS | FAIL | NOT_RUN
- Revoke → panggilan berikut ditolak: PASS | FAIL | NOT_RUN
- Lock → panggilan berikut ditolak:   PASS | FAIL | NOT_RUN
- Reconnect setelah unlock (izin ulang, read lagi): PASS | FAIL | NOT_RUN
- Hasil sel Claude:                  PASS | FAIL | PARTIAL | BLOCKED | PROVIDER_BLOCKED
- Bukti / catatan (tanpa data pribadi): <...>

2. SEL APLIKASI GEMINI
----------------------
- Opsi Pre-registered tersedia:      ya | tidak (→ PROVIDER_BLOCKED, risiko a; nama opsi yang tersedia: ...)
- Mode pendaftaran yang dipakai:     rahasia (confidential) | tanpa rahasia (public, keputusan owner)
- Connect:                           PASS | FAIL | NOT_RUN
- Fakta teknis (sebelum dicabut):
  - Alamat kembali (redirect URI):   <tulis persis, mis. https://oauth-redirect.googleusercontent.com/r/...>
  - resource di /authorize:          Ya | Tidak | Belum terlihat
  - /token dipanggil:                Ya | Tidak (Tidak setelah Izinkan → PROVIDER_BLOCKED, risiko b)
  - Permintaan kunci ditolak:        Ya | Tidak (Ya = rahasia/cara ditolak → risiko f, bukan b)
  - Cara membuktikan diri:           client_secret_basic | client_secret_post | none | Belum terlihat
  - resource di /token:              Ya | Tidak | Belum terlihat
  - Refresh terlihat:                Ya | Belum terlihat
- Read (frasa uji ditemukan):        PASS | FAIL | NOT_RUN
- Tulis ditolak (opsional, D5):      PASS | FAIL | NOT_RUN
- Revoke → panggilan berikut ditolak: PASS | FAIL | NOT_RUN
- Lock → panggilan berikut ditolak:   PASS | FAIL | NOT_RUN
- Reconnect setelah unlock (izin ulang, read lagi): PASS | FAIL | NOT_RUN
- Hasil sel Gemini:                  PASS | FAIL | PARTIAL | BLOCKED | PROVIDER_BLOCKED
- Bukti / catatan (tanpa data pribadi): <...>

3. OPSIONAL: PENUTUPAN PAKSA (T14)
----------------------------------
- Setelah End task, funnel status:   kosong | masih ada | NOT_RUN
- Jika masih ada, setelah app dibuka lagi: kosong | masih ada | NOT_RUN

4. BERSIH-BERSIH
----------------
- Akses jarak jauh dihentikan, berbagi dimatikan:  ya | tidak
- Kedua aplikasi dicabut di Mind Place:            ya | tidak
- Konektor uji dihapus di Claude dan Gemini:       ya | tidak
- funnel status kosong di akhir:                   ya | tidak
- Folder D:\mp-wp08-l dihapus, worktree dilepas:   ya | tidak

5. KESIMPULAN
-------------
- L sel Claude:                      PASS | FAIL | PARTIAL | BLOCKED | PROVIDER_BLOCKED | NOT_RUN
- L sel Gemini:                      PASS | FAIL | PARTIAL | BLOCKED | PROVIDER_BLOCKED | NOT_RUN
- Keputusan owner yang diperlukan:   <mis. mode tanpa rahasia untuk Claude (risiko f), penyempitan /r/* (risiko d), fallback DCR (risiko a)>
- Bug untuk unit perbaikan cloud:    <kosong atau jelaskan tanpa data pribadi>
```

---

## Daftar Periksa Sebelum Mengirim

- [ ] Semua isian terisi atau ditulis `NOT_RUN` dengan alasan.
- [ ] Tidak ada nama mesin, nama tailnet, alamat `*.ts.net`, ID aplikasi, rahasia, PIN, email, nama akun, isi obrolan, atau path pribadi.
- [ ] Fakta teknis dicatat **sebelum** aplikasi dicabut.
- [ ] `tailscale funnel status` kosong, folder `D:\mp-wp08-l` sudah dihapus, dan konektor uji sudah dihapus di kedua vendor.

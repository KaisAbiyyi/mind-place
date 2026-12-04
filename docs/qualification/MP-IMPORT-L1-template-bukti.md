# Template Bukti L1 (`MP-IMPORT-L1` / `MP-R1-WP01`)

Salin blok kode di bawah ini, isi dengan hasil dari mesin lokalmu, lalu kirimkan kembali.

> **ATURAN PRIVASI WAJIB — BACA SEBELUM MENGIRIM:**
> - **JANGAN** tempelkan judul percakapan, cuplikan prompt/balasan, atau teks pesan apa pun.
> - **JANGAN** tulis alamat email, nomor telepon, nama akun, PIN, kunci vault, atau path pribadi di komputermu.
> - **JANGAN** tulis nama berkas ekspor asli jika nama file tersebut memuat nama/email/identitas (pakai label generik seperti `chatgpt-zip-1`, `takeout-zip-1`, `claude-conv-000`).
> - Untuk alasan `raw_only` atau `warning`, salin **hanya baris kategori/kode** yang dicetak harness (sudah disamarkan oleh harness).
> - Jika uji UI app tidak dijalankan (misal karena dialog `Archive > Import` belum mendarat di cabang yang diuji), isi statusnya dengan `NOT_RUN` atau `BLOCKED` beserta alasannya.

---

## Template Siap Salin

```text
MP-IMPORT-L1 / MP-R1-WP01 — Laporan Bukti Lokal (Bebas Isi Pribadi)
==================================================================
SHA yang diuji (git rev-parse HEAD): <isi SHA exact>
Versi OS:                            Windows <10/11>, <Build/Version>, x64
Mode harness utama:                  vault (--vault) | legacy plaintext
Status Antivirus (AV):               aktif normal | exclusion sementara D:\mp-import-l1 karena EBUSY/EACCES | jeda real-time sementara karena EBUSY/EACCES (antivirus tidak dimatikan total)
Cek Get-MpPreference:                tidak ada pengecualian tersisa (atau tidak pernah menambah pengecualian)

1. CHATGPT
----------
- ChatGPT (.zip):
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1 (scanned / terbaca-projected / raw_only / partial [completeness] / rejected / dilewati-source_removed):
    scanned=<n>, projected=<n>, raw_only=<n>, partial=<n>, rejected=<n>, dilewati=<n>
  - Run 2 (idempotent):              already_complete=<true|false>, tambahan_baru=<0|n>, index_stats_sama=<ya|tidak>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>, evidence_mismatch=<0|n>, archive_mismatch=<0|n>
  - Sisa lock sentinel:              lock_sentinels_removed=<2|n>
  - Catatan kategori/warning:        <hanya baris kategori bebas konten, atau "tidak ada">
- ChatGPT (folder ekstrak, jika diuji pada provider ini):
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1 sama persis dengan .zip?:  <ya | tidak | NOT_RUN>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>

2. GEMINI (Google Takeout — Gemini Apps)
----------------------------------------
- Gemini (.zip):
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1 (scanned / terbaca-projected / raw_only / partial [completeness] / rejected / dilewati-source_removed):
    scanned=<n>, projected=<n>, raw_only=<n>, partial=<n>, rejected=<n>, dilewati=<n>
  - Run 2 (idempotent):              already_complete=<true|false>, tambahan_baru=<0|n>, index_stats_sama=<ya|tidak>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>, evidence_mismatch=<0|n>, archive_mismatch=<0|n>
  - Sisa lock sentinel:              lock_sentinels_removed=<2|n>
  - Jalur kandidat terbaca:          <struktur jalur umum saja, mis. My Activity/Gemini Apps/MyActivity.html>
  - gemini_unread_time_line_shapes:  <hanya baris pola tersamarkan, atau "kosong">
  - Catatan kategori/warning:        <hanya baris kategori bebas konten>
- Gemini (folder ekstrak, jika diuji pada provider ini):
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1 sama persis dengan .zip?:  <ya | tidak | NOT_RUN>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>

3. CLAUDE.AI
------------
- Claude — Obrolan (.zip gabungan atau conversations-NNN.zip):
  - Bentuk ekspor:                   gabungan | split (jumlah part conversations: <n>, jumlah part projects: <n>)
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1 (scanned / terbaca-projected / raw_only / partial [completeness] / rejected / dilewati-source_removed):
    scanned=<n>, projected=<n>, raw_only=<n>, partial=<n>, rejected=<n>, dilewati=<n>
  - Run 2 (idempotent):              already_complete=<true|false>, tambahan_baru=<0|n>, index_stats_sama=<ya|tidak>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>, evidence_mismatch=<0|n>, archive_mismatch=<0|n>
  - File akun (users.json / login_history.json) dilewati?: <ya, tidak masuk candidate_members | tidak>
  - Sisa lock sentinel:              lock_sentinels_removed=<2|n>
  - Catatan kategori/warning:        <hanya baris kategori bebas konten>
- Claude — Projects split (projects-NNN.zip, jika ada):
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1:                           scanned=<n>, projected=<0|n>, raw_only=<n>, rejected=<0|n>
  - Run 2 (idempotent):              already_complete=<true|false>, tambahan_baru=<0|n>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>, evidence_mismatch=<0|n>
- Claude (folder ekstrak):
  - Status:                          PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
  - Run 1 cocok dengan jumlah .zip?: <ya | tidak | NOT_RUN>
  - Hash raw cocok nama berkas:      raw_hash_mismatch=<0|n>, evidence_mismatch=<0|n>, archive_mismatch=<0|n>

4. MODE PLAINTEXT LAMA (opsional, import_trio_local)
----------------------------------------------------
- Status:                            PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- Ringkasan singkat (jika dijalankan): <scanned/imported/deduplicated/raw_only/rejected, raw_blobs_hash_mismatch=0, unpreserved_bytes>

5. UJI UI APP (dijalankan owner sendiri; owner ketik PIN sendiri di app)
------------------------------------------------------------------------
- Dialog Import tersedia di build ini?: <ya | tidak — masih BLOCKED/menunggu PR UI Import dialog>
- Picker G6 (lokal diterima, OneDrive/jaringan ditolak): PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- Impor penuh lewat Import dialog (ketik PIN sendiri):  PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- Kunci vault (Lock) di tengah impor + lanjut ulang:    PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- Otorisasi kedaluwarsa (>1 jam) + lanjut ulang:        PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- Catatan UI (tanpa judul/teks/PIN):                    <mis. pesan error jika ada>

6. KESIMPULAN OVERALL
---------------------
- L1 CLI Harness (ekspor asli):      PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- L1 UI App:                         PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- MP-IMPORT-L1 Gabungan:             PASS | FAIL | PARTIAL | BLOCKED | NOT_RUN
- Catatan kendala / bug untuk cloud fix unit: <kosong atau jelaskan tanpa konten pribadi>
```

---

## Daftar Periksa Sebelum Mengirim

- [ ] Semua angka terisi sesuai output terminal (atau diisi `NOT_RUN` jika memang tidak dijalankan).
- [ ] Tidak ada judul percakapan, pesan, email, nama akun, jalur pribadi, nama berkas bermuatan identitas, atau PIN/kunci vault.
- [ ] Semua direktori `D:\mp-import-l1\run-*` dan sisa `.mp9c-*.lock` sudah dihapus dari komputer lokal.
- [ ] Cek `Get-MpPreference`: tidak ada pengecualian yang tersisa (dan Real-time protection kembali **On** jika sempat dijeda).

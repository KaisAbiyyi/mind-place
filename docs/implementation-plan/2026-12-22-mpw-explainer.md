# MPW: apa itu, apa yang R3 tambahkan, dan dua keputusan owner

* **Status:** PROPOSED (planner: Claude Opus 5.6, 2026-12-22). Bacaan untuk owner. Kontraknya tetap di [roadmap R3](2026-12-07-release-3-5-roadmap-and-r3-spec.md) dan empat brief R3.

## 1. Dua aplikasi, dua tugas

| | Mind Place | MPW (Mind Place Workstation) |
| --- | --- | --- |
| Tugas | ingatan: chat, dokumen, catatan, bukti | tempat kerja: menjalankan agent coding |
| Menjalankan AI? | tidak pernah | ya: Claude Code, Codex, Antigravity |
| Isi | vault terenkripsi | folder project, log sesi, riwayat pemakaian |
| Kalau yang lain mati | tetap jalan | tetap jalan |

## 2. Yang sudah dilakukan MPW hari ini

1. **Papan tugas.** Tugas punya prasyarat. Yang siap dikerjakan muncul di *Now*.
2. **Klaim.** Satu tugas dipegang satu agent. Klaim punya batas waktu dan nomor unik. Agent yang klaimnya sudah lewat tidak bisa melapor selesai.
3. **Folder terpisah.** Tiap tugas berjalan di git worktree sendiri, jadi agent tidak saling menimpa file.
4. **Menjalankan agent**, di latar atau di terminal interaktif.
5. **Gerbang selesai.** Agent tidak bisa menyatakan selesai sebelum daftar acceptance terpenuhi.
6. **Aturan dan konteks.** MPW menyusun aturan project ke file yang dibaca agent, dengan batas ukuran.
7. **Catatan pemakaian.** Token, waktu, dan hasil per sesi.

Yang belum selesai: alur owner dari awal sampai akhir (`MPW-WP25`, Review), uji perbandingan (`WP17`, menunggu owner), sambungan ke Mind Place (`WP19`), dan HP (`WP20`).

## 3. Yang R3 tambahkan

Hari ini agent mulai dari nol tiap sesi, dan sesi yang selesai hilang ke file log. R3 menyambung keduanya:

```text
Mind Place ──(2) konteks yang relevan──► MPW ──► agent bekerja
     ▲                                              │
     └──────(1) rekaman sesi, terenkripsi ──────────┤
                                                    ▼
             (4) catatan biaya dan mutu ◄── (3) serah tugas ke agent lain
```

| Paket | Contoh |
| --- | --- |
| **WP01 Rekaman sesi** | Kemarin Claude Code memperbaiki bug impor. Hari ini "kenapa kemarin pakai cara itu?" bisa dicari di Mind Place |
| **WP02 Konteks** | Codex mulai kerja dan langsung menerima keputusan project yang masih berlaku, dengan buktinya, dalam batas ukuran |
| **WP03 Serah tugas** | Limit Claude habis di tengah tugas. Codex melanjutkan dengan ringkasan keadaan, dan Claude yang lama dipastikan berhenti |
| **WP04 Catatan** | Terlihat apakah konteks itu benar menghemat token dan menaikkan hasil, atau hanya menambah biaya |

## 4. Keputusan A: log sesi yang belum terenkripsi

**Apa isinya.** Semua yang tampil di layar agent: perintah, potongan kode, isi file yang dibaca, pesan error. Kadang ada rahasia, misalnya agent mencetak isi `.env`.

**Kenapa bisa teks biasa.** Vault hanya bisa ditulisi saat Mind Place terbuka. Agent bisa bekerja saat Mind Place terkunci. Jadi hasilnya harus menunggu di suatu tempat. Hari ini MPW **sudah** menyimpannya sebagai teks biasa di `.mindplace/daemon/`, tanpa jadwal hapus. CLI agent sendiri juga menyimpan salinan teks biasa di foldernya, di luar kendali MPW.

| Pilihan | Cara | Untung | Rugi |
| --- | --- | --- | --- |
| **A. Antrean sementara** (dua aplikasi) | teks biasa, dihapus ≤ 24 jam setelah tersimpan di vault, batas 512 MiB per project | lebih baik dari hari ini, tanpa kripto baru | selama menunggu, program di akun Windows yang sama bisa membacanya |
| **B. Antrean tersegel** (satu aplikasi) | MPW mengenkripsi dengan kunci publik vault; hanya Mind Place yang bisa membuka | antrean aman walau Mind Place terkunci | butuh ADR dan perubahan `security-core`; salinan milik CLI agent tetap teks biasa |
| **C. Wajib terbuka** | agent hanya boleh jalan saat Mind Place terbuka | tidak ada antrean | kerja berhenti saat vault terkunci; MPW tidak lagi mandiri |

**Diputuskan owner 2026-12-22:** A selama MPW dan Mind Place masih dua aplikasi. Begitu menjadi satu aplikasi, **B wajib**. Pilihan C tidak dipakai. Rancangan keduanya ada di [log sesi: mode A dan B](2026-12-22-agent-session-log-modes.md).

## 5. Keputusan B: empat hal yang harus beres sebelum R3

R3 membuat Mind Place menyimpan **semua** sesi agent otomatis. Datanya lebih banyak dan lebih sensitif, jadi dasarnya harus kuat dulu.

| Gerbang | Artinya | Kalau dilewati |
| --- | --- | --- |
| `MP-SEC-13` | password ikut mengunci kunci data | orang atau program di akun Windows lu bisa membuka vault tanpa password |
| `MP-9C3` | yang dihapus tetap terhapus setelah restore | sesi berisi rahasia yang sudah dihapus muncul lagi dari backup lama |
| `MP-SEC-15` | satu peta ancaman | celah antara dua aplikasi tidak ada yang memeriksa |
| `MP-CI-QUAL-01` | CI menolak perubahan yang memperlambat | target kecepatan R3 dan R4 tidak bisa dibuktikan |

**Diputuskan owner 2026-12-22:** wajib keempatnya. Akibatnya, R3 mulai lebih lambat. Ini bukan kerja tambahan, karena keempatnya memang syarat "Trust & Continuity" dan hanya dimajukan. Selama menunggu, `MPW-WP25` dan `WP17` tetap bisa jalan karena tidak menyentuh vault.

# Daftar issue: R2, R3 + MPW, dan gerbang kepercayaan

* **Status:** PROPOSED (planner: Claude Opus 5.6, 2026-12-22). Diminta owner 2026-12-22.
* **Isi:** semua masalah yang ditemukan saat meninjau rencana, di mana diselesaikan, dan siapa yang bergerak.
* **Bukan** pengganti Notion. Status task tetap di Notion. Issue GitHub yang sudah dibuka: [#300](https://github.com/KaisAbiyyi/mind-place/issues/300) untuk kontributor (`ISS-TR-15`).

**Tingkat.** `P1` = harus selesai sebelum rilis yang disebut. `P2` = harus selesai atau diterima owner secara tertulis. `P3` = dicatat, tidak menahan rilis.
**Status.** `BUKA`, `DIRENCANAKAN` (sudah punya kriteria lulus), `BUTUH OWNER`, `SELESAI` (dengan SHA).

## 1. Dibukanya usulan dari cloud (R2)

Owner menyetujui jalur ini pada 2026-12-22. Yang ikut terbuka:

| ID | Tingkat | Masalah | Diselesaikan di | Status |
| --- | --- | --- | --- | --- |
| `ISS-R2-01` | P1 | ADR-018 dan kontrak masih melarang semua tulis dari cloud. Persetujuan owner belum mengubah dokumen itu | [R2 §3](2026-12-22-release-2-remote-write-spec.md), `R2-ADR-A01`–`A03` | DIRENCANAKAN |
| `ISS-R2-02` | P1 | Chat jahat bisa menyuruh AI mengirim usulan palsu. Usulan tampak rapi, owner bisa salah setuju | bukti wajib + tinjauan owner; `R2-WP01-A11`, `R2-WP02-A08` | DIRENCANAKAN |
| `ISS-R2-03` | P1 | Teks chat diketik ulang oleh AI, jadi bisa salah atau dikarang | label "disalin oleh AI"; `R2-WP01-A05` | DIRENCANAKAN |
| `ISS-R2-04` | P1 | Bukti dari cloud dihitung pada teks yang disamarkan, bisa menunjuk tempat yang salah | server mencari kutipan di teks asli; `R2-WP01-A04` | DIRENCANAKAN |
| `ISS-R2-05` | P2 | Usulan menumpuk dan owner tidak sadar | daftar "Menunggu ditinjau", kedaluwarsa 7 hari, kuota; `R2-WP01-A18` | DIRENCANAKAN |
| `ISS-R2-06` | P2 | Izin tulis yang lupa dicabut | izin 30 hari, kill switch, layar akses; `R2-WP01-A08` | DIRENCANAKAN |
| `ISS-R2-07` | P2 | Isi yang sudah lewat claude.ai atau Gemini tersimpan di vendor | tidak bisa diselesaikan Mind Place; ditulis di layar izin | BUTUH OWNER (terima risiko) |
| `ISS-R2-08` | P2 | Dokumen bertentangan soal Gemini: rencana 27 November memasukkannya ke R2, MAIN-PLAN §6 dan `AGENTS.md` menundanya | owner memutuskan Gemini wajib (2026-12-22); dokumen disamakan di `R2-ADR-A02` | DIRENCANAKAN |
| `ISS-R2-09` | P2 | PC terkunci atau tidur = tidak bisa dijangkau dari HP. Setelah auto-lock ada, ini makin sering | "Tetap terhubung sampai jam …" di [`MP-SEC-13`](2026-12-22-trust-gate-plan.md) | BUTUH OWNER |
| `ISS-R2-10` | P1 | Tulis dari Gemini web belum pernah dicoba di akun owner, padahal wajib untuk R2 | uji pancing sebelum engine: `R2-PROBE-A01`–`A03` | DIRENCANAKAN |
| `ISS-R2-11` | P2 | Setelah Mind Place dikunci, Gemini harus disambung ulang dari pengaturannya; Claude tidak (uji 2026-12-06) | notifikasi izin sudah ada; berkurang dengan pilihan di `ISS-R2-09` | BUKA |

## 2. MPW dan R3

Penjelasan lengkapnya di [penjelasan MPW](2026-12-22-mpw-explainer.md).

| ID | Tingkat | Masalah | Diselesaikan di | Status |
| --- | --- | --- | --- | --- |
| `ISS-MPW-01` | P1 | Log sesi agent disimpan sebagai teks biasa di disk | A selama dua app, B wajib saat jadi satu: [rancangan](2026-12-22-agent-session-log-modes.md) | DIRENCANAKAN |
| `ISS-MPW-02` | P1 | Log dipotong diam-diam di 1 MiB, dan gagal tulis log diabaikan. Transcript terlihat lengkap padahal tidak | R3-WP01: batas 64 MiB dan celah yang terlihat | DIRENCANAKAN |
| `ISS-MPW-03` | P1 | Proses agent lama bisa masih hidup setelah tugas pindah ke agent lain, jadi dua agent menulis kode yang sama | R3-WP03: bukti seluruh pohon proses mati | DIRENCANAKAN |
| `ISS-MPW-04` | P1 | R3 menaikkan jumlah data sensitif sebelum password mengunci kunci vault | empat gerbang R3 disetujui owner 2026-12-22, `R3-GATE-A01` | DIRENCANAKAN |
| `ISS-MPW-05` | P2 | CLI agent sendiri juga menyimpan transcript teks biasa di foldernya. Itu di luar kendali MPW | mode A: dijelaskan di UI. Mode B: profil terisolasi dan retensi, `INT-LOG-A07` | DIRENCANAKAN |
| `ISS-MPW-06` | P2 | Antrean log menumpuk selama Mind Place terkunci | batas 512 MiB per project, peringatan di 80% | DIRENCANAKAN |
| `ISS-MPW-07` | P2 | Alur owner dari awal sampai akhir (`MPW-WP25`) masih `Review` | selesaikan sebelum R3-WP01 dimulai | BUKA |
| `ISS-MPW-08` | P2 | `ports.rs` baru berisi nama dan health; sambungan ke Mind Place belum ada | `MPW-WP19`, R3-WP01, R3-WP02 | DIRENCANAKAN |
| `ISS-MPW-09` | P3 | `mpw task answer` belum memeriksa siapa yang menjawab | R3-WP03, sebelum jawaban dipakai sebagai izin | BUKA |
| `ISS-MPW-10` | P3 | Status Notion `MPW-WP12`, `WP16`, `WP21` tertinggal dari GitHub | `MP-DOC-01` | BUKA |
| `ISS-MPW-11` | P1 | `AGENTS.md` dan kontrak MPW melarang Mind Place menjalankan agent. Menyatukan app melanggar itu | ADR penyatuan sebelum kode, `INT-ADR-A01` | BUTUH OWNER |
| `ISS-MPW-12` | P1 | Log mode A yang tertinggal saat pindah ke satu app tetap teks biasa | migrasi, `INT-LOG-A05` | DIRENCANAKAN |

## 3. Gerbang kepercayaan

Rinciannya di [gerbang kepercayaan](2026-12-22-trust-gate-plan.md).

| ID | Tingkat | Masalah | Diselesaikan di | Status |
| --- | --- | --- | --- | --- |
| `ISS-TR-01` | P1 | Password tidak ikut membungkus kunci vault; akun Windows yang sama cukup | `MP-SEC-13` | DIRENCANAKAN |
| `ISS-TR-02` | P1 | Backup membawa bungkus DPAPI. Setelah `MP-SEC-13`, backup lama tetap punya kelemahan itu | `TRUST-SEC13-A05` + keputusan backup lama | BUTUH OWNER |
| `ISS-TR-03` | P1 | Data yang dihapus bisa kembali dari backup lama | `MP-9C3` | DIRENCANAKAN |
| `ISS-TR-04` | P1 | Hapus masih logis, belum fisik | `MP-9C2` | DIRENCANAKAN |
| `ISS-TR-05` | P1 | `main` belum diproteksi (`protected=false`, 0 ruleset, dicek 2026-12-22) | `MP-GOV-04`, issue #139 | BUTUH OWNER |
| `ISS-TR-06` | P1 | Tidak ada auto-lock saat idle, sleep, atau layar terkunci (tidak ditemukan di kode) | `MP-SEC-13` | DIRENCANAKAN |
| `ISS-TR-07` | P1 | Sertifikat code signing belum dipesan; waktu tunggunya di luar kendali | `MP-REL-01` | BUTUH OWNER |
| `ISS-TR-08` | P2 | Tidak ada gerbang p95 di CI | `MP-CI-QUAL-01` | DIRENCANAKAN |
| `ISS-TR-09` | P2 | Helper tunnel yatim (#110). Perbaikannya di `MP-SEC-10`, masih `Review` | terima dan tutup | BUKA |
| `ISS-TR-10` | P2 | #179 SQLCipher: `Cargo.lock` di `main` sudah `sqlcipher-src 420.0.0`, versi yang disebut memperbaiki. Issue belum ditutup | verifikasi ulang dengan RustSec, lalu tutup | BUKA |
| `ISS-TR-11` | P2 | #180: `rustix` sudah 1.1.6. `glib 0.18.5` masih ada, hanya di target Linux menurut catatan issue | pengecualian bertanggal, tinjau saat Tauri naik | BUKA |
| `ISS-TR-12` | P2 | #181: tujuh lisensi ditolak kebijakan ketat | keputusan distribusi | BUTUH OWNER |
| `ISS-TR-13` | P3 | #182: temuan CodeQL. `MP-SEC-12-R4` sudah `Done`, issue masih terbuka | cek lalu tutup | BUKA |
| `ISS-TR-14` | P2 | Migrasi vault v9 → v10 dengan persetujuan (#229) menahan `MP-R1-WP10` | `MP-R1-WP03-F1`, sedang dikerjakan | BUKA |
| `ISS-TR-15` | P2 | ChatGPT dan Codex belum setara, dan owner tidak punya langganan untuk mengujinya | kontributor, [issue #300](https://github.com/KaisAbiyyi/mind-place/issues/300); sampai ada bukti, selnya `NOT_RUN` atau `DEFERRED` | BUKA |

## 4. Aturan memakai daftar ini

1. Masalah baru masuk sini pada hari ditemukan, dengan ID berikutnya. ID tidak dipakai ulang.
2. `SELESAI` butuh SHA dan ID kriteria yang lulus.
3. Rilis tertahan oleh `P1` yang belum `SELESAI`. `P2` boleh lewat hanya dengan kalimat penerimaan dari owner.
4. Issue GitHub dibuat saat tasknya diklaim, sesuai MAIN-PLAN §7.

# Roadmap Release 1–5 dan master spec Release 3: Mind Place × MPW

* **Status:** PROPOSED. Berlaku setelah owner mengadopsinya lewat merge.
* **Riwayat:** disusun Neon 2026-12-07; direvisi Claude Opus 5.6 2026-12-22 setelah dibandingkan dengan kode dan keputusan owner terbaru.
* **Acuan:** [`MAIN-PLAN.md`](../MAIN-PLAN.md), [work packages R1/R2](2026-11-27-release-1-2-work-packages.md)
* **Repo:** `KaisAbiyyi/mind-place` (arsip, memori, MCP) dan `KaisAbiyyi/mind-place-workstation` / MPW (runner, compiler, ledger)

## 1. Peta dokumen

| Release | Hasil untuk user | Spec |
| --- | --- | --- |
| R1 | Arsip dan catatan bisa dibaca agent lokal, Claude, dan Gemini | [Work packages](2026-11-27-release-1-2-work-packages.md) (sedang integrasi, tidak diubah di sini) |
| R2 | Claude dan Gemini bisa mengusulkan catatan dari jauh; owner yang menerbitkan | [Spec R2](2026-12-22-release-2-remote-write-spec.md) |
| R3 | Sesi agent tersimpan, konteks siap pakai, dan task bisa pindah provider | dokumen ini + empat brief di §4 |
| R4 | Memori tahu mana yang berlaku, pencarian mengerti maksud, dan catatan dirapikan berkala | [Spec R4](2026-12-22-release-4-memory-spec.md) |
| R5 | Bukti terukur terhadap alternatif lain | §8, belum dirinci |
| Tonggak kepercayaan | Kunci, hapus, pulih, dan bukti rilis bisa dipercaya | [Gerbang kepercayaan](2026-12-22-trust-gate-plan.md) |
| Penyatuan aplikasi | MPW dan Mind Place jadi satu app, log sesi tersegel | [Log sesi: mode A dan B](2026-12-22-agent-session-log-modes.md) |

Cara mengukur, aturan keamanan, dan format acceptance untuk R2–R4 ada di satu tempat: [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md). Semua masalah terbuka ada di [daftar issue](2026-12-22-issue-register.md). Penjelasan MPW untuk owner ada di [penjelasan MPW](2026-12-22-mpw-explainer.md).

## 2. Yang berubah dari versi 7 Desember

1. **R2 tinggal tiga paket.** Workspace board dan claims (`MP-R2-WP03`, `WP04`) sudah dipindah owner ke jalur MPW pada 30 November.
2. **R3 dibangun di atas kode MPW yang sudah ada.** Fence, compiler deterministik, ledger, skills, dan port sudah ada di sana. Rencana lama membuatnya lagi.
3. **`MPW-WP19` diserap** `R3-WP01` (port, identitas sumber, conformance) dan `R4-WP01` (CNF v1.1). Pemasangan UI MPW di shell Mind Place tetap di `MPW-WP19`, karena bukan bagian R3. `MPW-WP20` tetap menunggu `MPW-WP19`.
4. **Invariant 5 diperbaiki.** Cloud tidak lagi "tetap read-only", karena R2 membuka usulan. R3 tidak menambah apa pun ke cloud.
5. **Rumus cache dan klaim zero-loss diperbaiki.** Rinciannya di tabel koreksi tiap brief.
6. **Kurasi berkala dijalankan MPW**, bukan Mind Place.

## 3. Gerbang sebelum R3 dimulai

R3 mulai menyimpan **semua** transcript agent. Itu menaikkan jumlah dan sensitivitas data, sementara beberapa task kepercayaan di MAIN-PLAN masih diurutkan setelah R2 tanpa tanggal.

| Gerbang | Kenapa sebelum R3 | Tanpa ini |
| --- | --- | --- |
| `MP-SEC-13` password membungkus kunci vault | hari ini kunci dilindungi DPAPI, jadi proses dengan user Windows yang sama menjadi titik lemah | transcript baru punya perlindungan sama lemahnya |
| `MP-9C3` forget bertahan setelah restore | sesi agent sering memuat hal yang ingin dihapus | data yang dihapus bisa hidup lagi dari backup |
| `MP-SEC-15` satu threat model | R3 menambah lawan baru: runner dan teks dari agent | uji keamanan tersebar tanpa peta |
| `MP-CI-QUAL-01` uji per SHA dan gerbang p95 | semua target R3 dan R4 berbentuk p95 | target hanya menjadi tulisan |

- [ ] `R3-GATE-A01`: keempatnya `Done` di Notion dengan SHA, **atau** owner menulis pengecualian per item beserta risikonya.
- [ ] `R3-GATE-A02`: R2 rilis dan branch `integration/r3-mpw` dibuat dari `main` terbaru.

R4 punya prasyarat tambahan: `MP-JOB-01` dan `MP-CUR-03` untuk `R4-WP04`.

Cara mengerjakan dan acceptance keempat gerbang ada di [gerbang kepercayaan](2026-12-22-trust-gate-plan.md) §4 dan §5.

## 4. Release 3: paket dan urutan

```text
Gerbang R3
   └─► R3-WP01 jembatan + simpan sesi
          ├─► R3-WP02 context compiler ─► R3-WP03 pindah provider ─┐
          └─► R3-WP04 ledger, langkah 1–4 ─────────────────────────┴─► WP04 langkah 5 ─► kandidat R3
```

| Paket | Brief | Repo utama | Lulus jika (ringkas) | Gate |
| --- | --- | --- | --- | --- |
| **R3-WP01** | [Jembatan dan simpan sesi](2026-12-07-r3-wp01-bridge-light-mcp-ingest.md) | keduanya | 8 titik mati paksa tanpa duplikat; setiap kehilangan terlihat; kunci bridge tidak bisa membaca arsip; katalog ≤ 6 KiB | C + L + IR |
| **R3-WP02** | [Context compiler](2026-12-07-r3-wp02-cache-aware-context-compiler.md) | MPW | byte sama lintas OS; budget tidak terlewati; prefix 100% stabil; p95 ≤ 250 ms | C + L + IR |
| **R3-WP03** | [Pindah provider](2026-12-07-r3-wp03-handoff-packet-fencing.md) | keduanya | proses lama terbukti mati sebelum yang baru mulai; fakta tidak bisa dipalsukan model; ≥ 4 dari 5 task lanjut tanpa mengulang konteks | C + L + IR |
| **R3-WP04** | [Ledger](2026-12-07-r3-wp04-token-latency-quality-ledger.md) | MPW | token cocok dengan hitungan tangan; data hilang tidak menjadi nol; biaya lintas provider satu task | C + L |

PR Mind Place masuk `integration/r3-mpw` sebagai Draft. Kandidat R3 adalah satu-satunya PR Ready ke `main`, dengan satu run 100K. PR MPW mengikuti CI repo itu; kandidat R3 mencatat **pasangan SHA** kedua repo.

### Hubungan dengan task kanonis

| Paket | Menyerap atau memperluas |
| --- | --- |
| R3-WP01 | `MP-11L`, sebagian `MP-11F` (named pipe tetap di sana), sebagian `MPW-WP19` |
| R3-WP02 | `MP-11O`, bagian MPW dari `MP-11A`, `MPW-WP07` |
| R3-WP03 | claim MPW (`claims.rs`), `MP-WS-03` untuk alur lintas provider |
| R3-WP04 | ledger `MPW-WP10`, keputusan `MP-NEW-B` |

## 5. Invariant R3

1. **Raw dulu.** Sesi masuk arsip apa adanya. Yang tidak sempat tersimpan dicatat sebagai gap, tidak disembunyikan.
2. **Bagian tetap tidak berubah di tengah sesi.** Perubahan berlaku di dispatch berikutnya.
3. **Satu task, satu worker hidup.** Dijamin dua lapis: fence untuk database, proses lama terbukti mati untuk file.
4. **Token dihitung sekali.** Angka provider adalah kebenaran; overhead hanya rincian; yang tidak diketahui tetap tidak diketahui.
5. **R3 tidak menambah apa pun ke cloud.** Katalog dan izin cloud sama persis dengan hasil R2.
6. **Mind Place tidak menjalankan model atau agent.** MPW tetap bisa bekerja tanpa Mind Place.
7. **Teks bukan perintah.** Transcript, handoff, dan klaim agent tidak pernah menjadi izin atau perintah yang dijalankan.

## 6. Uji gabungan R3

Dijalankan pada pasangan SHA kandidat, di perangkat owner, dengan repo sintetis.

| ID | Langkah | Lulus jika |
| --- | --- | --- |
| `R3-E2E-A01` | Task bugfix diberikan ke Claude Code | konteks memuat keputusan yang terbit; agent memakai profil light |
| `R3-E2E-A02` | Biarkan ≥ 6 turn | `prefix_stable` = 100%; `cache_read_ratio` warm dilaporkan sesuai definisi WP02 |
| `R3-E2E-A03` | Kunci Mind Place di tengah sesi | agent tetap bekerja; 0 tulis ke vault; peringatan terlihat |
| `R3-E2E-A04` | Simulasikan limit provider | semua proses Claude mati; paket handoff siap; sesi masuk arsip setelah vault dibuka |
| `R3-E2E-A05` | Lanjutkan di Codex | test lulus tanpa user mengetik konteks |
| `R3-E2E-A06` | Coba menulis dengan kredensial dan dispatch lama | semuanya ditolak, 0 perubahan |
| `R3-E2E-A07` | Lihat ledger | satu task, dua provider, biaya gabungan, dan status rekonsiliasi benar |
| `R3-E2E-A08` | Lupakan sesi pertama, lalu backup dan restore | canary tidak ditemukan di mana pun |
| `R3-E2E-A09` | Cabut pairing MPW | MPW tetap bisa menjalankan task tanpa memori |

- [ ] A01, A02, A04, dan A05 diulang 5 kali (`ACC-03`). A03 dan A06–A09 wajib lulus setiap kali.
- [ ] Upgrade dari R2, backup, restore, dan baseline `AGENTS.md` lulus.
- [ ] Owner menerima kandidat.

## 7. Keputusan yang dibutuhkan dari owner

| No | Keputusan | Rekomendasi planner | Dibutuhkan sebelum | Jawaban owner |
| --- | --- | --- | --- | --- |
| 1 | Membuka usulan tulis dari cloud lewat amendment ADR | **Setuju**, hanya usulan ke quarantine sendiri | `MP-R2-WP01` | **DISETUJUI** 2026-12-22, dengan syarat issue-nya didaftar. PR amendment ADR tetap wajib |
| 2 | Gemini ikut hosted write di R2 (dokumen masih bertentangan) | **Ikut**, dan semua dokumen diselaraskan; ChatGPT tetap ditunda, dibuka untuk kontributor di [issue #300](https://github.com/KaisAbiyyi/mind-place/issues/300) | `MP-R2-WP01` | **DIPUTUSKAN** 2026-12-22: web client Claude **dan** Gemini wajib bisa menulis kurasi di R2 |
| 3 | Empat gerbang sebelum R3 (§3) | **Wajib** semuanya | `R3-WP01` | **DISETUJUI** 2026-12-22 |
| 4 | Log sesi MPW tetap plaintext selama menunggu vault dibuka | Mode A selama dua app terpisah | `R3-WP01` | **DIPUTUSKAN** 2026-12-22: A sekarang, **B wajib** begitu jadi satu app; [rancangan keduanya](2026-12-22-agent-session-log-modes.md) |
| 5 | Nomor versi | Tabel di bawah | rilis R1 | **ARAHAN OWNER** 2026-12-22: tidak ada `0.10`; tetap `0.9.x` sampai password mengunci data, lalu `v1.0.0` |
| 6 | Hybrid search | Putuskan setelah laporan tahap A | `R4-WP03` tahap B | belum perlu |
| 7 | Auto-lock menutup akses dari HP | Default terkunci, dengan pilihan "Tetap terhubung sampai jam …" | `MP-SEC-13` | belum ditanyakan |
| 8 | Menjalankan agent di dalam Mind Place | Perlu ADR: hari ini `AGENTS.md` melarang orkestrasi agent di app | penyatuan aplikasi | arah disebut owner 2026-12-22, ADR belum ada |

**Nomor versi (arahan owner 2026-12-22).** Tidak ada angka dua digit, jadi `0.10` tidak pernah dipakai. Seri `0.9.x` dipakai sampai password benar-benar mengunci data. Setelah itu baru `1.0.0`.

| Release | Versi | Syarat nomor |
| --- | --- | --- |
| R1 | `v0.9.0` | — |
| R2 | `v0.9.5` | `0.9.1`–`0.9.4` disediakan untuk perbaikan R1 |
| Gerbang kepercayaan G1 | `v1.0.0` | `MP-SEC-13`, `MP-9C3`, `MP-SEC-15`, `MP-CI-QUAL-01` `Done`; sebelum itu perbaikan memakai `0.9.6`–`0.9.9` |
| R3 | `v1.1.0` | setelah `v1.0.0` |
| R4 | `v1.2.0` | — |
| R5 | `v1.3.0` | — |

Seri `0.9.x` hanya punya sembilan nomor sesudah `0.9.0`. Perbaikan kecil digabung, bukan dirilis satu per satu. Sisa syarat "Trust & Continuity" (hapus fisik, uji gangguan, sertifikat, dan lainnya) tetap menjadi tonggak di [gerbang kepercayaan](2026-12-22-trust-gate-plan.md).

## 8. Release 4 dan 5

Release 4 dirinci di [spec R4](2026-12-22-release-4-memory-spec.md).

### Release 5 — Evaluation Harness & Head-to-Head Proof (3 WP)
* **R5-WP01 — Standard Memory Benchmark Runner:** Harness otomatis untuk subset LongMemEval, LoCoMo, dan stress-test skala besar dengan fixed judge & multi-seed runs.
* **R5-WP02 — Cross-Provider Coding & Handoff Suite:** Suite task coding/debugging multi-sesi lintas Claude → Codex → Gemini (Pass@1, redundant tool-call ratio, `$/solved task`).
* **R5-WP03 — Head-to-Head Showdown & Regression Gate:** Komparasi identik melawan Stateless, Naive RAG, **Hermes Agent**, serta rival indie terpilih (**`ai-memory`**, **`MemPalace`**, **`XERJ`**, **`Orka`**) sekaligus regression gate otomatis tiap perubahan Context Compiler.

R5 memakai ekspor ledger R3-WP04, gold set R4-WP03, dan harness `MPW-WP17`. Rinciannya ditulis setelah R3 rilis.

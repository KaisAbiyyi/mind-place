# Baseline R2–R4: performa, keamanan, dan format acceptance

* **Status:** PROPOSED (planner: Claude Opus 5.6, 2026-12-22). Berlaku setelah diadopsi owner lewat merge.
* **Berlaku untuk:** [Release 2](2026-12-22-release-2-remote-write-spec.md), [Release 3](2026-12-07-release-3-5-roadmap-and-r3-spec.md), [Release 4](2026-12-22-release-4-memory-spec.md).
* **Kalau bentrok:** `MAIN-PLAN.md` dan ADR yang sudah diterima menang. Dokumen ini hanya mengatur cara mengukur, cara mengamankan, dan cara menyatakan lulus.

Semua spec R2–R4 merujuk ke ID di sini (`PERF-*`, `SEC-*`, `ACC-*`) supaya aturannya tidak ditulis ulang berbeda-beda.

---

## 1. Performa: ukur dulu, baru optimasi

### 1.1 Angka yang sudah ada

Ini satu-satunya angka terukur yang boleh dikutip sebagai baseline. Kolom terakhir penting: tidak satu pun membuktikan target R2–R4 di vault terenkripsi pada perangkat owner.

| Jalur | Hasil | Kondisi | Yang belum dibuktikan |
| --- | --- | --- | --- |
| Ranked inspector, 1 juta chunk | median 2,156 ms | Windows runner hosted, 9 sampel, warm | p95, vault, perangkat owner |
| Context inspector, 1 juta chunk | median 14,982 ms | sama | sama |
| Context inspector, 100 ribu chunk | median 27,936 ms | sama | sama |
| Retrieval inspector lewat WebView2 | p95 199,1 ms (10 request) | perangkat 16 GiB, 3.000 source, termasuk UI | corpus besar, sampel cukup |
| Initial sync, 1 juta chunk | 87,6 s | Phase 1E | vault |
| No-op sync, 1 juta chunk | 3,16 s | Phase 1E | vault |
| Ukuran index, 1 juta chunk | 691 MB | Phase 1E | transcript agent |
| Katalog MCP baca lokal | 7.675 byte, 8 tool | commit `7870159`, diukur 2026-12-22 | - |
| Katalog MCP cloud | 5.610 byte, 6 tool | sama | - |
| Tiga tool untuk profil light (`context_build`, `memory_search`, `memory_fetch`) | 4.810 byte | sama, tanpa kurung array | `handoff_read` belum ada |

Ukuran katalog = panjang `serde_json::to_vec` dari `mcp::catalog()` / `mcp::cloud_catalog()`, tanpa envelope JSON-RPC.

### 1.2 Aturan pengukuran

| ID | Aturan |
| --- | --- |
| **PERF-01** | **Baseline sebelum target.** Langkah pertama tiap WP yang punya target latency adalah merekam kondisi sekarang. Target di spec berstatus `TARGET (belum diukur)` sampai receipt ada. |
| **PERF-02** | **Pisahkan tahap.** Rekam per tahap: tunggu giliran store, query SQLite, baca dan dekripsi, bungkus output, transport. Angka total saja tidak cukup untuk memutuskan optimasi. |
| **PERF-03** | **Dua lingkungan.** `H` = Windows runner hosted (deteksi regresi). `D` = perangkat owner 16 GiB, build release, vault terenkripsi (dasar klaim ke user). Hasil `H` tidak boleh dipakai sebagai klaim `D`. |
| **PERF-04** | **Tier corpus sintetis.** `S` = 10 ribu chunk, `M` = 100 ribu, `L` = 1 juta. Selalu sebut jumlah source dan byte. "100 ribu dokumen" (MP-10C) bukan "100 ribu chunk". |
| **PERF-05** | **Sampel.** Median butuh ≥ 30 sampel. p95 butuh ≥ 200 sampel dari ≥ 20 query berbeda. p99 butuh ≥ 1.000. Di bawah itu, tulis median dan maksimum saja. |
| **PERF-06** | **Cold dan warm dipisah.** Warm = setelah 20 query pemanasan. Cold = proses baru, setelah unlock. Cold dilaporkan median dan maksimum dari ≥ 10 kali start. |
| **PERF-07** | **Beban campuran.** Jalur yang menulis diuji sambil query interaktif berjalan, karena semua jalur berbagi satu giliran store (`StoreTurn`). |
| **PERF-08** | **Gerbang regresi.** Di `H`, bandingkan base dan head pada job yang sama, urutan bergantian. Gagal jika median head > 1,20× base **dan** selisihnya > 5 ms, di dua run berturut-turut. |
| **PERF-09** | **Optimasi harus punya bukti.** mmap, `cache_size`, paralelisme, format biner, dan cache baru hanya masuk jika receipt menunjukkan tahap itu ≥ 20% dari waktu total, dan hasil sesudahnya membaik tanpa mengubah output. |
| **PERF-10** | **Receipt tanpa isi.** Receipt JSON memuat SHA, lingkungan, tier, mode vault, jumlah sampel, distribusi, dan digest output. Tidak memuat query, judul, atau teks owner. |

### 1.3 Anggaran bersama

Semua angka ini `TARGET (belum diukur)` kecuali disebut lain. Owner atau planner boleh mengubahnya setelah baseline ada, dengan alasan tertulis. Implementor tidak boleh melonggarkan target di PR yang sama dengan kode yang gagal memenuhinya.

| Jalur | Target | Lingkungan |
| --- | --- | --- |
| Transaksi tulis menahan giliran store | p95 ≤ 50 ms, maksimum ≤ 200 ms | `D`, tier `M` |
| Query interaktif saat ada ingest | p95 ≤ 1,5× saat idle **dan** ≤ 250 ms | `D`, tier `M` |
| Lock sampai jalur baru berhenti melayani | ≤ 200 ms (watchdog yang ada), tanpa byte konten setelahnya | `D` |
| Tambahan memori proses Mind Place per release | ≤ 64 MiB pada beban puncak uji | `D` |
| Kerja background saat idle | 0 query periodik lebih rapat dari 60 s | `D` |

---

## 2. Keamanan

### 2.1 Aset dan lawan

Aset: raw archive, curated store, kunci vault, kredensial klien, transcript agent, dan worktree owner.

| ID | Lawan | Yang harus ditahan | Bukan klaim |
| --- | --- | --- | --- |
| **T-WEB** | Orang lain di internet yang menemukan URL Funnel | tidak dapat membaca, menulis, atau mengetahui keberadaan data | ketersediaan saat diserang volume besar |
| **T-CLIENT** | Klien hosted yang sah tapi keliru atau disusupi prompt | tidak keluar dari grant dan quarantine miliknya, tidak dapat publish | isi yang sudah dibaca klien tidak dapat ditarik lagi |
| **T-TEXT** | Teks jahat di chat, transcript, handoff, skill, atau repo | tetap data; tidak menjadi perintah, izin, atau rule aktif | model tetap bisa terpengaruh di luar batas Mind Place |
| **T-RUNNER** | CLI agent yang berjalan di worktree | tidak memegang kredensial bridge; hanya tool dan task miliknya | proses dengan user Windows yang sama dapat membaca file user itu |
| **T-STALE** | Worker lama, retry, replay, atau store yang di-reset | tidak dapat menimpa hasil worker baru | - |
| **T-DISK** | Orang yang mendapat salinan disk saat vault terkunci | konten vault tidak terbaca | log MPW dan transcript milik CLI berada di luar vault |

### 2.2 Aturan wajib

| ID | Aturan | Uji negatif minimum |
| --- | --- | --- |
| **SEC-01** | **ADR dulu.** Invariant yang berubah butuh amendment ADR yang diterima owner sebelum kode. | PR kode tanpa referensi ADR berstatus `ACCEPTED` ditolak reviewer |
| **SEC-02** | **Default deny, dicek dua kali.** Otoritas dicek saat admission dan lagi di dalam transaksi tulis. | revoke, rotate, dan lock di antara dua cek: tidak ada baris yang tersimpan |
| **SEC-03** | **Identitas dari kredensial.** Tier, klien, task, dan sesi berasal dari transport dan kredensial, tidak dari isi request. | body mengaku klien, tier, atau task lain: ditolak |
| **SEC-04** | **Hak paling kecil.** Satu kredensial untuk satu tugas. Kredensial ingest tidak dapat membaca arsip. | tiap kredensial baru diuji ke **semua** tool dan RPC; hanya daftar putihnya yang lolos |
| **SEC-05** | **Daftar tool bukan izin.** Tool di luar profil ditolak saat dipanggil, bukan hanya disembunyikan. | panggil langsung tool yang tidak ada di `tools/list` |
| **SEC-06** | **Digest dihitung server.** Hash dari klien hanya pembanding. | hash benar dengan isi diubah: ditolak |
| **SEC-07** | **Idempoten dan anti-replay.** `operation_id` sama dan isi sama → receipt lama. Isi beda → konflik. | replay 100×, dan balapan 2 penulis |
| **SEC-08** | **Teks tak tepercaya tetap di amplop.** Pakai `output_boundary` (MP-SEC-11). Perintah dari teks tidak pernah dijalankan. | fixture injeksi EN dan ID di setiap field teks |
| **SEC-09** | **Lock menang.** Lock menutup listener, menggagalkan request berjalan, dan mencabut token sesuai aturan jalurnya. | lock pada setiap tahap request |
| **SEC-10** | **Lupa berarti lupa di semua salinan.** Forget dan redaction menjangkau tabel, index, handoff, spool, dan cache baru. | canary dihapus → tidak ditemukan di jalur baca mana pun, termasuk setelah rebuild dan restore |
| **SEC-11** | **Tabel baru masuk backup.** Setiap tabel atau file otoritatif baru masuk backup, restore, dan migrasi pada PR yang sama. | backup → restore → digest logis sama |
| **SEC-12** | **Tidak ada rahasia di log, argv, URL, atau pesan error.** | canary token dicari di log, argv, receipt, dan bundle diagnostik |
| **SEC-13** | **Batas pada semua input.** Byte, jumlah, kedalaman, dan laju punya batas eksplisit. Input lebih besar ditolak, tidak dipotong diam-diam. | tepat di batas lolos; batas + 1 ditolak |
| **SEC-14** | **Kill switch.** Tiap jalur baru dapat dimatikan sendiri tanpa menghapus data, dan mati secara default pada upgrade. | matikan saat request berjalan; fitur lama tetap jalan |

`SEC-xx` adalah aturan dokumen ini dan tidak sama dengan task `MP-SEC-xx`.

### 2.3 Review

Perubahan di lock `mcp-write-authority`, `mcp-write-cloud`, `privacy-deletion`, `crypto-migration`, `backup`, `folder-authority`, `remote-gateway`, `mcp-parity-contract`, atau `crates/security-core` wajib mendapat review independen (**IR**) pada head SHA yang tepat. `mcp-write-cloud` ditambahkan di sini karena membuka otoritas tulis dari internet. Implementor tidak me-review dan tidak me-merge PR miliknya.

---

## 3. Acceptance: cara menyatakan lulus

### 3.1 Bentuk satu kriteria

Tiap kriteria punya ID stabil, misalnya `R3-WP01-A03`, dan lima unsur:

1. **Kondisi** yang diuji, termasuk input dan gangguan yang disuntik.
2. **Hasil** yang bisa dijawab ya atau tidak.
3. **Gate:** `C` cloud/CI, `L` perangkat owner, `O` keputusan owner, `IR` review independen.
4. **Bukti:** nama test, receipt, atau rekaman.
5. **Status:** `PASS`, `FAIL`, `PARTIAL`, `BLOCKED`, atau `NOT_RUN`.

Nama test dan perintah di spec adalah **nama yang harus dibuat**, kecuali disebut sudah ada.

### 3.2 Aturan penilaian

| ID | Aturan |
| --- | --- |
| **ACC-01** | WP selesai hanya jika semua kriteria wajib `PASS` pada SHA yang sama. Satu `NOT_RUN` berarti belum selesai. |
| **ACC-02** | Test pengganti tidak menaikkan status. Klien sintetis tidak membuktikan claude.ai. Runner hosted tidak membuktikan perangkat owner. |
| **ACC-03** | Skenario yang bergantung pada model dijalankan ≥ 5 kali. Laporkan jumlah lulus dan semua kegagalan. Jangan mengulang sampai hijau lalu melaporkan yang hijau saja. |
| **ACC-04** | Kegagalan karena provider (`429`, plan, region) dicatat `BLOCKED` dengan buktinya, tidak dihitung lulus atau gagal produk. |
| **ACC-05** | Kriteria keamanan tidak punya toleransi: satu pelanggaran = `FAIL`. |
| **ACC-06** | Klien vendor (claude.ai, Gemini) dioperasikan owner sendiri. Agent hanya menyiapkan kartu uji. |

### 3.3 Aturan berhenti

Implementor berhenti dan melapor ke owner jika:

- invariant perlu dilonggarkan supaya test lulus;
- baseline menunjukkan target meleset > 2× dan penyebabnya di luar scope WP;
- data nyata owner dibutuhkan untuk melanjutkan;
- spec bentrok dengan kode yang sudah di-merge;
- UI baru tidak punya pola di katalog (`BLOCKED-DESIGN`).

### 3.4 Definition of Done per WP

- [ ] Semua kriteria wajib `PASS` pada satu SHA, dengan tautan bukti.
- [ ] Baseline dan hasil akhir performa ada di receipt (jika WP punya target).
- [ ] Uji negatif untuk setiap `SEC-*` yang disebut WP lulus.
- [ ] Migrasi maju diuji dari skema rilis sebelumnya; app lama menolak skema baru dengan pesan jelas.
- [ ] Cara mematikan dan cara mundur ditulis dan sudah dicoba.
- [ ] IR `PASS` pada head SHA yang sama, bila WP bertanda IR.
- [ ] Baseline `AGENTS.md` dijalankan dan dilaporkan apa adanya.

---

## 4. Biaya CI

Perubahan kode di Mind Place mengikuti aturan **satu run 100K per release** (work packages §7): PR per WP tetap Draft ke integration branch; hanya kandidat rilis yang Ready. Run itu tercatat sekitar 16.959 detik (4,7 jam), jadi freeze sebelum Ready wajib. PR di repo MPW memakai CI repo itu dan tidak memicu 100K.

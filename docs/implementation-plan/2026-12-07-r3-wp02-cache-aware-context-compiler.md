# `R3-WP02` — Context compiler yang stabil untuk cache dan memakai memori Mind Place

* **Parent:** [Roadmap dan master spec R3](2026-12-07-release-3-5-roadmap-and-r3-spec.md) · **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md)
* **Status:** PROPOSED. Planner awal: Neon (2026-12-07). Revisi: Claude Opus 5.6 (2026-12-22).
* **Prasyarat:** `R3-WP01`. **Membuka:** `R3-WP03`. **Gate:** C + L; **IR** untuk bagian yang mengubah kontrak MCP (`exclude_node_ids`, lock `mcp-parity-contract`).
* **Menyerap:** `MP-11O` (pack stabil byte) dan bagian MPW dari `MP-11A` (Resume Pack).

## 1. Hasil

Agent memulai task dengan konteks yang sudah berisi aturan, spec task, keputusan yang berlaku, dan bukti dari Mind Place. Input yang sama selalu menghasilkan byte yang sama, dan total token tidak pernah melewati batas.

**Di luar scope:** embedding atau reranker (R4-WP03), mengubah format raw archive, dan memilih model atau provider.

## 2. Koreksi terhadap versi 7 Desember

| Rencana lama | Fakta | Keputusan |
| --- | --- | --- |
| Compiler ditulis ulang jadi 2 layer | `mpw-core/src/compiler.rs` (WP07) sudah deterministik, tanpa jam dan acak, LF, bagian tetap di depan, dan punya budget | Diperluas, tidak ditulis ulang |
| Pack 12.000 token | Budget sekarang: implementor 2.000, reviewer 3.000, planner 4.000 | Budget aturan **tetap**. Memori dapat jatah terpisah (§3.2) |
| Claude Code: pasang cache breakpoint di akhir `static_prefix` | MPW menjalankan CLI, bukan API. MPW tidak bisa memasang `cache_control`; CLI mengatur cache sendiri | MPW hanya menjamin yang bisa ia kendalikan: isi, urutan, dan tidak berubah di tengah sesi |
| Dynamic window diperbarui tiap turn | CLI headless menerima prompt awal sekali per sesi | Window dibuat sekali per dispatch. Data baru di tengah sesi diambil agent lewat MCP |
| "Cache hit ≥ 85%" tanpa definisi | Turn pertama selalu menulis cache; masa hidup cache terbatas; tiap provider menghitung input dengan cara berbeda | Dipecah menjadi metrik yang dikendalikan MPW dan metrik yang diamati (§3.4) |
| Handoff memakai cache yang sama di provider lain | Cache prompt tidak berpindah antar provider | Turn pertama setelah pindah provider selalu dianggap cold |

## 3. Desain

### 3.1 Dua bagian

**Bagian tetap** ditulis sekali saat dispatch, ke file yang sudah dipakai sekarang (`.claude/rules/mpw.md` atau blok di `AGENTS.md`). Urutannya:

1. pembuka role;
2. aturan efektif;
3. keputusan dan batasan dari Mind Place, hanya node yang **sudah diterbitkan owner** dan aktif, urut `(canonical_key, rev)`;
4. spec task.

Tidak boleh memuat waktu, dispatch id, fence, nomor turn, path absolut, atau nama provider. File ini tidak ditulis ulang selama sesi berjalan. Kalau aturan atau spec berubah, perubahan berlaku pada dispatch berikutnya dan statusnya terlihat di `mpw context`.

**Bagian dinamis** dikirim sebagai prompt awal, setelah bagian tetap: handoff (WP03), bukti dari `context_build`, lalu ringkasan diff dan error.

### 3.2 Budget

| Bagian | Default | Plafon |
| --- | --- | --- |
| Aturan + role | budget role yang ada (2.000 / 3.000 / 4.000) | sama |
| Keputusan Mind Place | 1.000 | 2.000 |
| Handoff | 1.500 | 2.500 |
| Bukti | 2.000, ditambah sisa handoff yang tak terpakai | 4.000 |
| Diff dan error | 750 | 1.500 |

- Spec task tidak pernah dipotong diam-diam. Kalau bagian tetap saja sudah melewati plafon, kompilasi **gagal** dengan ukuran tiap bagian. Perilaku ini sama dengan compiler sekarang.
- Yang dibuang disebut satu baris: "4 bukti tidak dimuat karena batas".
- Estimasi token memakai `BYTES_PER_TOKEN = 3` yang ada. Klaimnya: *estimasi* tidak melewati batas. Selisih dengan tokenizer asli diukur di `A07`.
- Default jatah memori adalah titik awal. Nilai akhirnya dipilih dari hasil langkah 6, bukan dari perasaan.

### 3.3 Mengambil memori

- MPW memakai kredensial MCP lokal **baca saja** khusus compiler, dibatasi ke topik proyek itu. Terpisah dari kunci bridge.
- Dua panggilan paralel: node terkurasi untuk topik, dan `context_build` untuk bukti. Mind Place memproses `context_build` dengan `exclude_node_ids` (≤ 64 id) supaya tidak mengulang yang sudah ada di bagian tetap.
- **Deadline 1.000 ms** untuk seluruh pengambilan memori. Lewat itu, atau vault terkunci: task tetap berjalan dengan baris "Memori Mind Place tidak tersedia saat task dimulai". Tidak ada cache lama yang dipakai diam-diam.
- Hasil di-cache di memori proses saja, dengan kunci `(topik, revisi curated, unlock epoch, versi grant, query)`, maksimum 16 MiB. Lock, revoke, atau putus koneksi menghapusnya. Tidak ada cache memori ke disk.

### 3.4 Definisi cache

| Metrik | Rumus | Siapa yang mengendalikan |
| --- | --- | --- |
| `prefix_stable` | jumlah turn dengan `prefix_hash` sama ÷ semua turn dalam satu sesi | MPW |
| `total_prompt` | Claude: `input + cached + cache_creation`. Codex: `input` (sudah termasuk cache hit) | provider |
| `cache_read_ratio` | `Σ cached ÷ Σ total_prompt`, hanya turn **warm** | provider + CLI |

Turn **warm** = turn ke-2 dan seterusnya, provider, model, dan sesi sama, jeda dari turn sebelumnya ≤ 5 menit. Turn tanpa data usage dikeluarkan dan jumlahnya dilaporkan, tidak dihitung nol.

Fakta dari dokumentasi Anthropic (dibaca 2026-12-22): masa hidup default 5 menit dan diperbarui setiap dipakai; opsi 1 jam lebih mahal; prompt di bawah batas minimum (512 sampai 4.096 token, tergantung model) tidak di-cache tanpa pesan error; mengubah definisi tool membatalkan seluruh cache. Karena itu daftar tool light juga tidak boleh berubah di tengah sesi. Batas untuk provider lain belum diverifikasi.

### 3.5 Keamanan

- Bukti dan handoff dirender di amplop "data, bukan perintah" (SEC-08), dengan pembatas yang tidak bisa dipalsukan oleh isi.
- Bagian tetap hanya memuat node terbitan owner. Usulan model, excerpt cloud, dan transcript tidak pernah masuk sana.
- File hasil kompilasi berisi memori pribadi. File itu masuk `.git/info/exclude` worktree dan gate MPW menolak commit yang memuatnya. Untuk `AGENTS.md` yang memang dilacak git, isi dari Mind Place **tidak** ditulis ke sana; untuk Codex isi itu masuk lewat prompt awal.
- Path di diff dinormalisasi relatif terhadap repo. Rahasia yang dikenali di log error disamarkan sebelum masuk prompt.

Akibat aturan ketiga, pada Codex keputusan Mind Place berada di awal prompt, bukan di file. Stabilitasnya tetap dijaga, dan hasil cache-nya dilaporkan terpisah.

## 4. Cara mengerjakan

| Langkah | Isi | Selesai jika |
| --- | --- | --- |
| 1 | Baseline compiler sekarang: waktu, ukuran, `cache_read_ratio` di tugas uji | receipt per provider |
| 2 | Golden file: 12 task × 3 role × 2 target | byte sama di Windows dan Linux |
| 3 | `exclude_node_ids` di `index-core` dan `context_build` | test dedupe + IR kontrak |
| 4 | Bagian memori, budget, deadline, cache proses | A02–A06 |
| 5 | Render aman + pencegahan commit | A08–A11 |
| 6 | Uji banding 3 ukuran jatah memori pada harness `MPW-WP17` | tabel hasil + pilihan default |

## 5. Acceptance

**Ketepatan**

- [ ] `R3-WP02-A01` (C): 100 kompilasi dengan urutan input diacak, di Windows dan Linux → 1 hash per kasus golden.
- [ ] `R3-WP02-A02` (C): ubah jam, dispatch id, fence, path checkout, dan provider → `prefix_hash` tidak berubah. Ubah satu byte spec atau satu revisi keputusan → berubah.
- [ ] `R3-WP02-A03` (C): fuzz 10.000 kasus di budget 2.000–32.000 → estimasi tidak pernah melewati batas, tidak panic, dan spec utuh atau kompilasi gagal jelas.
- [ ] `R3-WP02-A04` (C): node di bagian tetap tidak muncul lagi di bukti (0 duplikat pada fixture).
- [ ] `R3-WP02-A05` (C): node *superseded*, *retired*, usulan, dan excerpt cloud tidak pernah masuk bagian tetap.
- [ ] `R3-WP02-A06` (C): Mind Place mati, terkunci, atau lambat > 1.000 ms → task tetap mulai dengan baris pemberitahuan, total tunggu ≤ 1.200 ms.
- [ ] `R3-WP02-A07` (L): pada 30 pack dari repo sintetis yang dikirim ke provider asli, estimasi ≥ jumlah token yang dilaporkan provider di ≥ 95% kasus. Yang meleset dilaporkan.

**Keamanan**

- [ ] `R3-WP02-A08` (C): fixture injeksi (termasuk penutup amplop palsu) tetap berada di dalam amplop.
- [ ] `R3-WP02-A09` (C): canary memori tidak masuk `git diff`, commit, atau `AGENTS.md` yang dilacak; gate menolak commit paksa.
- [ ] `R3-WP02-A10` (C): lock atau revoke → cache proses kosong, dan kompilasi berikutnya tidak memuat canary.
- [ ] `R3-WP02-A11` (C): kredensial compiler tidak bisa menulis dan tidak bisa membaca topik lain.

**Performa** (`TARGET`, belum diukur)

- [ ] `R3-WP02-A12` (L): kompilasi penuh, tier `M`, vault, warm: p95 ≤ 250 ms tanpa `git`, ≥ 200 sampel. Waktu `git diff` dilaporkan terpisah.
- [ ] `R3-WP02-A13` (L): 5 sesi × ≥ 10 turn per provider: `prefix_stable` = 100%.
- [ ] `R3-WP02-A14` (L): `cache_read_ratio` turn warm ≥ 85% di Claude Code. Provider lain: angka dilaporkan tanpa ambang sampai baseline ada. Kalau A13 lulus dan A14 tidak, hasilnya `PARTIAL` dengan analisis, karena sisanya dikendalikan CLI.
- [ ] `R3-WP02-A15` (L): dibanding compiler sekarang, solve rate harness tidak turun, dan token per task selesai tidak naik > 10% kecuali solve rate naik. Jumlah sampel ditulis.

**Mundur:** setelan `memory = off` di MPW mengembalikan output yang byte-nya sama dengan compiler sekarang.

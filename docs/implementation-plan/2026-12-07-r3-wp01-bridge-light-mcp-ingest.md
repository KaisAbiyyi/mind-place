# `R3-WP01` — Jembatan MP ↔ MPW, katalog ringan, dan penyimpanan sesi agent

* **Parent:** [Roadmap dan master spec R3](2026-12-07-release-3-5-roadmap-and-r3-spec.md) · **Aturan bersama:** [baseline](2026-12-22-r2-r4-performance-security-acceptance-baseline.md)
* **Status:** PROPOSED. Planner awal: Neon (2026-12-07). Revisi: Claude Opus 5.6 (2026-12-22).
* **Prasyarat:** gerbang R3 di roadmap §3, R2 rilis. **Membuka:** `R3-WP02`, `R3-WP03`, `R3-WP04`.
* **Gate:** C + L + **IR**. **Lock:** `mcp-write-authority` (otoritas ingest), `privacy-deletion` (forget sesi), `backup` (tabel baru), `mpw-integration`.
* **Menyerap:** `MPW-WP19` (bagian port, identitas sumber, conformance) dan `MP-11L` (simpan transcript di akhir sesi). `MP-11F` diserap sebagian: jalur lokal ya, named pipe dengan peer check tetap di `MP-11F`.

## 1. Hasil

Setiap sesi agent yang dijalankan lewat MPW tersimpan di Mind Place, termasuk kalau prosesnya mati mendadak atau Mind Place sedang terkunci. Agent dapat membaca memori lewat empat tool saja.

**Di luar scope:** perubahan cloud tier, kurasi otomatis, mengganti transport MCP yang ada, dan menangkap sesi agent yang dijalankan di luar MPW.

## 2. Koreksi terhadap versi 7 Desember

| Rencana lama | Fakta di kode | Keputusan |
| --- | --- | --- |
| Port baru `MemoryBridgePort` | `MemoryPort` dan `ArchivePort` sudah ada di `mpw-core/src/ports.rs` (baru berisi nama dan health) | Perluas dua port itu |
| Spool baru `~/.mpw/spool/*.jsonl`, `fsync` per baris | MPW sudah menulis output sesi ke `.mindplace/daemon/<dispatch>.stdout.log` | Pakai log itu sebagai spool dan simpan **cursor**. Tidak ada salinan plaintext kedua, tidak ada `fsync` tambahan di jalur runner |
| Klaim "verbatim, zero-loss" | Log itu berhenti diam-diam di 1 MiB (`OUTPUT_LIMIT`), dan gagal tulis juga diam-diam | Batas per sesi dinaikkan ke 64 MiB dan setiap kehilangan dicatat sebagai **gap** yang terlihat |
| Named pipe "memakai pola `native_capture_ipc`" | `native_capture_ipc` memakai loopback TCP dengan descriptor ber-ACL, HMAC, dan nonce | Pakai pola yang sudah ada dan sudah ditinjau itu |
| Migrasi tanpa menyebut hak akses | - | Kredensial bridge hanya bisa ingest dan simpan handoff |
| Target schema < 10 KB | Tiga tool pertama sudah 4.810 byte | Target diperketat jadi **≤ 6 KiB** supaya benar-benar menjaga ukuran |

## 3. Desain

### 3.1 Alur

```text
CLI agent ─► log sesi MPW (sudah ada, di disk)
                 │  pembaca menyimpan cursor {file, offset, hash rantai}
                 ▼
          batch ≤ 64 pesan / ≤ 1 MiB ──HMAC──► Mind Place (unlocked)
                                                  │ hitung ulang hash
                                                  │ tulis raw + metadata, satu transaksi
                 cursor maju ◄── IngestAck ───────┘
```

Runner tidak pernah menunggu Mind Place. Kalau Mind Place mati atau terkunci, cursor diam dan log tetap di disk.

### 3.2 Protokol bridge

- **Transport:** loopback TCP, port acak, descriptor di folder data dengan ACL owner-only yang diverifikasi sebelum dibaca (`ipc_acl.rs`).
- **Pairing:** owner menyetujui MPW sekali di Connections. Kunci bridge khusus MPW dan bisa dicabut sendiri. Nama klien dari MPW hanya teks tampilan.
- **Dua arah saling membuktikan:** sebelum payload apa pun dikirim, server membuktikan memegang kunci lewat challenge. Descriptor basi atau port yang diambil proses lain tidak menerima isi sesi.
- **Tiap frame:** HMAC atas versi, metode, nonce, epoch, dan digest body. Nonce berulang ditolak.
- **Metode, daftar putih:** `hello`, `session_open`, `session_append`, `session_close`, `handoff_store` (dipakai WP03). Tidak ada metode baca arsip.
- **Yang membaca adalah agent**, dengan kredensial MCP lokal miliknya sendiri, terpisah dari kunci bridge. Kunci bridge tidak pernah masuk env, argv, atau worktree runner.

### 3.3 Isi batch

```json
{
  "schema_version": "1",
  "source_key": "src:v1:<sha256>",
  "dispatch_id": "dsp-<32 hex>",
  "claim_store_id": "<uuid>",
  "fence": 7,
  "first_seq": 41,
  "messages": [
    {"seq": 41, "role": "assistant", "kind": "text", "raw": "<baris asli dari CLI>",
     "sha256": "<pembanding>", "observed_at": "2026-12-22T06:00:00Z"}
  ],
  "gaps": [{"after_seq": 40, "reason": "LOG_LIMIT", "lost_bytes": 5120}]
}
```

Aturan:

1. `source_key` memakai algoritma stable source identity Mind Place (kontrak keselarasan MPW no. 3), bukan ID buatan MPW.
2. Server menghitung hash sendiri dari `raw`. Beda dengan `sha256` → `HASH_MISMATCH`.
3. `(source, seq)` sama dan hash sama → dilewati. Hash beda → `SEQUENCE_CONFLICT`, arsip tidak berubah.
4. `raw` disimpan apa adanya. Bentuk rapi untuk index adalah turunan yang bisa dibangun ulang.
5. Pemakaian token **tidak** dikirim di sini. Pemiliknya ledger MPW (WP04).
6. Model dan waktu yang tidak diberikan CLI dikosongkan, tidak ditebak.

### 3.4 Gema memori

Transcript agent berisi hasil `context_build` dan `memory_fetch`, yaitu salinan isi Mind Place. Kalau ikut diindeks, pencarian akan makin penuh duplikat.

- Hasil tool Mind Place dikenali dari **nama tool pada panggilannya**, bukan dari tebakan isi. Raw tetap disimpan, tetapi ditandai `echo` dan tidak masuk index.
- Output tool lain masuk index maksimum 4 KiB pertama per hasil. Raw tetap utuh.
- Sesi agent tidak ikut otomatis ke klien cloud. Tiap sesi adalah source baru yang belum diberi izin (default deny ADR-018).

### 3.5 Saat vault terkunci

Log MPW tetap plaintext di disk dengan akses owner-only, seperti sekarang. Ini **bukan** perlindungan setara vault, dan CLI juga menyimpan transcript-nya sendiri. Yang dijamin:

- Mind Place tidak membuat salinan plaintext baru.
- Setelah `IngestAck` dan sesi selesai, log dihapus paling lambat 24 jam kemudian (bisa diatur; 0 = langsung).
- Total log yang menunggu dibatasi 512 MiB per project. Di 80% muncul peringatan. Di 100% MPW berhenti memulai sesi baru; sesi berjalan mencatat gap. Data lama tidak dibuang diam-diam.

**Ini mode A**, berlaku selama MPW dan Mind Place masih dua aplikasi (keputusan owner 2026-12-22). Begitu menjadi satu aplikasi, **mode B** (log tersegel) wajib dan mode A tidak tersedia. Rancangan keduanya, migrasi, dan acceptance ada di [log sesi: mode A dan B](2026-12-22-agent-session-log-modes.md).

Supaya B tidak menulis ulang R3, paket ini memakai interface `SessionSpool` sejak awal. Cursor, gap, dan ingest tidak boleh mengetahui bentuk file di bawahnya.

### 3.6 Profil light

Empat tool: `context_build`, `memory_search`, `memory_fetch`, `handoff_read`. Nama sama dengan katalog penuh.

- Profil diikat ke **kredensial**, bukan flag yang bisa diganti runner. Tool lain ditolak saat dipanggil (SEC-05).
- `handoff_read` tidak menerima `task_id` bebas. Task diambil dari kredensial sesi.
- Kredensial sesi berlaku selama dispatch, dicabut saat dispatch berhenti atau fence naik.
- `verify:repo` atau test menjaga ukuran, supaya katalog tidak pelan-pelan membesar.

## 4. Perubahan per modul

| Repo | Modul | Isi |
| --- | --- | --- |
| mind-place | `integration-core/src/mcp.rs` | `McpProfile`, `light_catalog()`, `HandoffRead`, penolakan di dispatch |
| mind-place | `integration-core/src/bridge.rs` *(baru)* | protokol §3.2 tanpa UI |
| mind-place | `archive-core/src/session_ingest.rs` *(baru)* | tulis raw idempoten + gap |
| mind-place | `state-core` | `agent_sessions`; masuk backup, restore, forget, rebuild pada PR yang sama |
| mind-place | `src-tauri` | hidup dan mati mengikuti unlock epoch; pairing di Connections (gap protocol, EN + ID) |
| MPW | `mpw-core/src/ports.rs` | operasi nyata di `ArchivePort` dan `MemoryPort` |
| MPW | `mpw-daemon/src/mp_bridge.rs`, `ingest_cursor.rs` *(baru)* | klien bridge dan cursor persisten |
| MPW | `mpw-core/src/spool.rs` *(baru)* | interface `SessionSpool` + implementasi `PlainSpool` (mode A) |
| MPW | `mpw-daemon/src/runtime.rs` | batas log, gap, retensi, lewat `SessionSpool` |
| MPW | `mpw-cli` | `mpw bridge status`, `mpw bridge flush` |

Workspace MPW melarang `unsafe`, jadi klien bridge memakai `std::net` biasa.

## 5. Cara mengerjakan

| Langkah | Isi | Selesai jika |
| --- | --- | --- |
| 1 | Baseline: throughput log runner, ukuran sesi nyata per CLI (hanya angka), latency baca Mind Place saat idle | receipt ada |
| 2 | Fixture transcript sintetis tiga CLI, termasuk baris rusak, 10 MiB, dan gema memori | fixture disetujui reviewer |
| 3 | `session_ingest` + migrasi + backup/forget | A01–A05, A12 |
| 4 | Protokol bridge + uji negatif | A06–A09 |
| 5 | Cursor, gap, retensi di MPW | A02, A10 |
| 6 | Profil light + `handoff_read` (mengembalikan kosong sampai WP03) | A11, A13 |
| 7 | Uji tiga CLI asli di perangkat owner dengan repo sintetis | A14, A15 |

## 6. Acceptance

**Keutuhan data**

- [ ] `R3-WP01-A01` (C): replay seluruh sesi 3× → jumlah pesan sama, semua sisanya dilaporkan sebagai duplikat.
- [ ] `R3-WP01-A02` (C + L): daemon dan Mind Place dimatikan paksa di 8 titik (sebelum tulis log, setelah log, sebelum kirim, di tengah kirim, sebelum commit, setelah commit, sebelum ack, setelah ack) → setelah start, semua baris yang sudah sampai di log tersimpan, 0 duplikat, dan sesi yang mati sebelum log selesai diberi gap `END_UNKNOWN`.
- [ ] `R3-WP01-A03` (C): isi beda pada `seq` yang sama → `SEQUENCE_CONFLICT`, digest arsip tidak berubah.
- [ ] `R3-WP01-A04` (C): sesi melewati batas log → ada gap dengan jumlah byte; UI menampilkan "sebagian tidak tersimpan". Tidak ada sesi yang ditandai lengkap kalau punya gap.
- [ ] `R3-WP01-A05` (C): `raw` yang dibaca kembali identik byte-per-byte dengan baris fixture, termasuk Unicode dan CRLF.

**Keamanan**

- [ ] `R3-WP01-A06` (C): kunci bridge dicoba ke semua tool MCP dan metode lain → hanya lima metode §3.2 yang lolos.
- [ ] `R3-WP01-A07` (C): server palsu di port yang ada di descriptor basi → MPW mengirim **0 byte** isi sesi.
- [ ] `R3-WP01-A08` (C): replay nonce, HMAC salah, epoch lama, ACL descriptor longgar, dan kunci dicabut → ditolak, 0 baris berubah.
- [ ] `R3-WP01-A09` (C + L): canary kunci bridge tidak ada di env, argv, worktree, log, dan receipt runner.
- [ ] `R3-WP01-A10` (L): vault dikunci di tengah sesi → 0 tulis setelah lock; setelah dibuka semua tertulis; log sesi selesai terhapus sesuai retensi.
- [ ] `R3-WP01-A11` (C): setiap tool di luar empat tool dipanggil langsung dengan kredensial light → ditolak. `handoff_read` tidak bisa membaca task lain.
- [ ] `R3-WP01-A12` (C): forget satu sesi → canary hilang dari pencarian, fetch, index hasil rebuild, dan restore. Katalog dan test cloud tetap tidak berubah.
- [ ] `R3-WP01-IR` (IR): `PASS` pada head SHA yang sama.

**Performa** (`TARGET`, belum diukur kecuali disebut)

- [ ] `R3-WP01-A13` (C): `serde_json::to_vec(&light_catalog()).len() ≤ 6.144`. Dasar terukur: tiga tool pertama 4.810 byte.
- [ ] `R3-WP01-A14` (L): tambahan waktu di jalur output runner p95 ≤ 5 ms per baris dan throughput turun ≤ 5% dibanding baseline langkah 1.
- [ ] `R3-WP01-A15` (L): 10.000 pesan tertunda dikuras sambil query interaktif berjalan → memenuhi baseline §1.3, dan selesai ≤ 60 s.
- [ ] `R3-WP01-A16` (C): pada tier `M` + 20% pesan sesi agent, kualitas pencarian gold set MP-10A tidak turun, dan 0 hasil bertanda `echo` muncul.

**Fungsi**

- [ ] `R3-WP01-A18` (C): `PlainSpool` lulus suite `SessionSpool`; tidak ada kode ingest atau cursor yang membuka file log langsung.
- [ ] `R3-WP01-A17` (L): Claude Code dan Codex memanggil empat tool lewat config dari MPW. Antigravity: `PASS`, atau `PROVIDER_BLOCKED` dengan bukti kalau CLI-nya tidak memberi output yang bisa ditangkap.

**Mundur:** cabut pairing MPW. Ingest berhenti, sesi yang sudah masuk tetap terbaca, MPW kembali bekerja tanpa Mind Place seperti sekarang.

# Lapang

Peta penggunaan disk untuk macOS berbentuk kotak-kotak (treemap): makin besar
kotaknya, makin besar isinya. Lapang juga menandai folder build/cache dan git worktree
yang bisa dibersihkan, serta membaca kesehatan SSD.

![Treemap dan daftar isi folder](docs/treemap.jpg)

Gambar di halaman ini memakai disk demo berisi data buatan.

## Pasang

Butuh macOS dan [Rust](https://rustup.rs).

```bash
git clone https://github.com/Aybis/lapang.git
cd lapang
./bundle.sh
open Lapang.app
```

## Cara pakai

1. **Scan.** Saat dibuka, seluruh disk di-scan sekali. Untuk folder tertentu:
   `open Lapang.app --args ~/Downloads`.
2. **Jelajahi.** Klik kotak untuk masuk. "⬆ Naik" atau Esc untuk naik, "⬅ Kembali" ke
   folder sebelumnya. Tombol Home dan Library langsung pindah tanpa scan ulang.
3. **Cek kandidat.** Tab "Kandidat bersih" berisi folder build/cache minimal 50 MB dan
   semua worktree, urut dari yang terbesar.
4. **Hapus.** Klik ikon 🗑 di kanan baris, atau klik kanan lalu "Pindahkan ke Trash".
   Selalu ada konfirmasi. Ruang baru lega setelah Trash dikosongkan.
5. **Scan ulang** kalau isi disk sudah berubah.

Di terminal, tanpa menghapus apa pun:

```bash
cargo run --release -- --report ~               # folder terbesar dan kandidat bersih
Lapang.app/Contents/MacOS/lapang --ssd          # kesehatan SSD
Lapang.app/Contents/MacOS/lapang --access       # cek izin (dari terminal memakai izin terminal)
```

## Hasil

### Kandidat bersih

![Tab Kandidat bersih](docs/kandidat.jpg)

| Label | Artinya |
|---|---|
| **AMAN** | dibuat ulang otomatis (node_modules, target, .next, Pods, ...) |
| **CEK** | biasanya bisa dibuat ulang, tapi lihat dulu |
| **WORKTREE AMAN** | tidak ada perubahan, sudah merged, sudah di-push |
| **WORKTREE CEK** | salah satu syarat itu belum terpenuhi (arahkan kursor untuk alasannya) |

Squash atau rebase merge tidak bisa dibuktikan git, jadi tampil sebagai "belum merged".
AMAN pada worktree tidak berarti worktree itu sedang tidak dipakai.

### Kesehatan SSD

<img src="docs/ssd.jpg" alt="Kesehatan SSD" width="342">

Data SMART NVMe dibaca langsung lewat IOKit, tanpa `smartctl`. SSD lewat casing USB
biasanya tidak terbaca.

### Pengukuran

Di satu Mac Apple Silicon dengan sekitar 2,7 juta file:

| | |
|---|---|
| Scan seluruh disk | sekitar 14 detik (lebih lama saat cache dingin atau ada dialog izin) |
| Ditulis ke SSD saat scan | 0 MB |
| Memori | sekitar 450 MB |

Scan hanya membaca ukuran file. Lapang tidak membuat log, cache, atau database.

## Full Disk Access

macOS tidak mengizinkan aplikasi meminta izin ini sendiri. Lapang menampilkan panduan
kalau izinnya belum ada: System Settings > Privacy & Security > Full Disk Access.

Setelah kode diubah dan di-build ulang, izin lama tidak berlaku lagi (tanda tangan
ad-hoc): hapus Lapang dari daftar lalu tambahkan lagi. Agar izin bertahan, buat
sertifikat "Code Signing" di Keychain Access (Certificate Assistant), lalu jalankan
`LAPANG_SIGN_ID="nama sertifikat" ./bundle.sh`.

Folder milik root tetap tidak terbaca walau izin sudah diberikan.

## Batasan

- Hapus selalu lewat Trash. "Put Back" di Finder tidak tersedia, jadi kembalikan
  dengan menyeretnya manual.
- File di bawah 1 MB digabung menjadi satu baris per folder.
- Ukuran APFS clone dan snapshot tidak dipisahkan.
- Ruang yang tidak bisa dihitung per file tampil sebagai kotak "tersembunyi".

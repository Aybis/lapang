# Lapang

Peta penggunaan disk untuk macOS (peta kotak-kotak: makin besar kotaknya, makin besar isinya), plus daftar
folder build/cache dan git worktree yang bisa dibersihkan.

```bash
./bundle.sh && open Lapang.app
```

Ringkasan di terminal, tanpa menghapus apa pun:

```bash
cargo run --release -- --report ~
```

## Cara pakai
- Saat dibuka, seluruh disk di-scan sekali. Tombol Home, Library, dan lainnya
  hanya berpindah folder; pakai "Scan ulang" untuk membaca lagi.
- Tab "Kesehatan SSD": data SMART NVMe (umur, suhu, total tulis/baca).
  `Lapang.app/Contents/MacOS/lapang --ssd` mencetaknya di terminal.
- Klik kotak atau baris untuk masuk; "⬆ Naik" atau Esc untuk naik.
- Ikon 🗑 di kanan baris (atau klik kanan) memindahkan ke Trash; "⬅ Kembali" ke folder sebelumnya.
- Aman untuk SSD: scan hanya membaca ukuran file. Terukur 0 MB ditulis untuk 2,7 juta file.
- Tab "Kandidat bersih": folder minimal 50 MB dan semua worktree.

## Full Disk Access
macOS tidak mengizinkan aplikasi meminta izin ini sendiri. Lapang menampilkan panduan
kalau izinnya belum ada: System Settings > Privacy & Security > Full Disk Access.

Setelah kode diubah dan di-build ulang, izin lama tidak berlaku lagi (tanda tangan
ad-hoc): hapus Lapang dari daftar lalu tambahkan lagi. Agar izin bertahan, buat
sertifikat "Code Signing" di Keychain Access (Certificate Assistant), lalu jalankan
`LAPANG_SIGN_ID="nama sertifikat" ./bundle.sh`.

Folder milik root tetap tidak terbaca walau izin sudah diberikan.

## Arti label
- **AMAN**: dibuat ulang otomatis (node_modules, target, .next, ...).
- **CEK**: biasanya bisa dibuat ulang, tapi lihat dulu.
- **WORKTREE AMAN**: tidak ada perubahan, sudah merged, sudah di-push.
  Squash/rebase merge tidak bisa dibuktikan git, jadi tampil sebagai "belum merged".

## Batasan
- Hapus selalu lewat Trash; ruang baru lega setelah Trash dikosongkan.
  "Put Back" di Finder tidak tersedia, jadi kembalikan dengan menyeretnya manual.
- File di bawah 1 MB digabung menjadi satu baris per folder.
- Ukuran APFS clone dan snapshot tidak dipisahkan.
- Folder yang dilindungi macOS butuh Full Disk Access (System Settings > Privacy & Security).

# Olah Video: catatan proyek

> **Aturan:** setiap update fitur dan perbaikan bug langsung ditulis di file ini (bagian "Riwayat perubahan"), dan status di daftar perbaikan ikut diperbarui.

## Analisis tes 30 Desember 2026

Bahan: screenshot aplikasi (video 149 detik), `hasil.mp4` (720p, 29,97 fps, 4,3 detik), dan rekaman layar 7 detik saat video asli `DSC_0017` diputar.

### Yang sudah jalan
- Potong dan buang klip: hasil ekspor hanya berisi klip yang dipakai, audio ikut.
- Getaran geser dan rotasi di `hasil.mp4` terukur kecil (sekitar 0,2 piksel pada 720p).

Catatan: rekaman layar tidak bisa dibandingkan frame per frame dengan hasil, jadi besar perbaikannya belum bisa diukur.

### Daftar perbaikan (belum dikerjakan)

| No | Masalah | Bukti / penyebab | Rencana | Status |
|----|---------|------------------|---------|--------|
| 1 | Tanda zoom kuning muncul di mana-mana | Puluhan tanda pendek di screenshot. Deteksi terlalu sensitif, gerak maju-mundur tangan ikut dianggap zoom | Syarat durasi dan total perubahan skala lebih ketat, gabungkan tanda berdekatan, tombol "Hapus semua tanda" | Belum |
| 2 | Rolling shutter otomatis kurang menghilangkan jelly | Koreksi terlambat setengah frame dan arah atas-bawah tidak dikoreksi | Kecepatan tengah frame + arah atas-bawah; kalibrasi disesuaikan; tombol "Ukur RS dari video ini" | Selesai, perlu tes |
| 3 | Panel setelan bisa beda dengan klip di preview | Panel "Klip 3", tapi garis posisi di 0,00 (klip 1). Geser slider tidak terlihat efeknya | Panel dan preview selalu mengikuti klip yang sama | Belum |
| 4 | Preview menampilkan klip yang sudah dibuang | Posisi awal ada di klip merah | Posisi otomatis lompat ke klip yang dipakai, tandai "dibuang" di preview | Belum |
| 5 | "Menyiapkan preview" lama | Video 149 detik ditampung di RAM, sekitar 1,7 GB | Preview dibaca bertahap dari disk, tambah persentase | Belum |
| 6 | Anti-jelly membuat jelly makin parah | Laporan tes (RS 0, anti-jelly 1,5). Dugaan: titik ukur per jalur terlalu sedikit | Default 0; diganti koreksi lengkung halus ("anti-wobble") | Selesai, perlu tes |
| 7 | Tepi hitam tipis | Terlihat di mode "Tanpa crop" (memang perilaku mode ini) | Pakai mode Crop kalau tidak mau tepi hitam | Bukan bug |
| 9 | Satu hentakan membuat seluruh klip di-crop sampai 2x | Zoom crop dihitung dari frame terburuk | Slider "maks crop" (default 1,15), koreksi dilemahkan hanya di sekitar hentakan | Selesai, perlu tes |
| 8 | Preview terlihat buram | Preview hanya selebar 480 piksel, hasil ekspor tidak | Pilihan kualitas preview | Belum |

Sisa urutan pengerjaan: 3, 4, 1, 5, 8.

### Analisis tes kedua (30 Des)
- Zip yang dikirim belum berisi perbaikan rolling shutter yang dicatat sebelumnya (kecepatan masih setengah frame terlambat, tanpa koreksi atas-bawah, anti-jelly default 1,0).
- `has1il.mp4` (anti-jelly 1,5): tepi kiri kotak bergelombang di beberapa frame. `hasil.mp4` (RS 1) tepinya lurus. Secara angka `hasil.mp4` juga lebih tenang.
- Penilaian mata pengguna: versi RS 0 terlihat bagus (berbeda dengan pengukuran, perlu dicek ulang).

### Tes berikutnya
1. Ekspor klip paling jelly dengan RS hasil kalibrasi pola, lalu dengan "Ukur RS dari video ini". Anti-wobble 0.
2. Rekam pola kalibrasi dengan resolusi dan fps yang sama dengan video.
3. Kirim hasil **dan file asli dari kamera** (bukan rekaman layar), 5-10 detik.

## Riwayat perubahan
- **30 Des 2026:** versi editor (timeline, preview langsung, anti-jelly, deteksi zoom). Analisis tes pertama dicatat.
- **30 Des 2026 (perbaikan):** koreksi rolling shutter memakai kecepatan tengah frame dan ikut mengoreksi arah atas-bawah; kalibrasi disesuaikan; anti-jelly default 0. Uji simulasi: selisih terhadap gambar tanpa jelly turun dari 10,66 (versi lama) ke 3,66 (tanpa koreksi: 14,86).
- **30 Des 2026 (stabilisasi + rolling shutter):** perbaikan RS di atas benar-benar diterapkan ke kode; tombol ukur RS dari video; analisis gerak 480 px, 80 titik, jangkauan lebih lebar; slider maks crop; anti-wobble halus (default 0). Simulasi (RS asli 0,60): kalibrasi pola 0,63 (lama 0,58), ukur dari video 0,62; selisih terhadap gambar tanpa jelly 2,24 tanpa koreksi, 2,26 versi lama, 1,42 versi baru. Rekaman layar 5 detik pertama: getaran sisa sekitar separuh versi lama.

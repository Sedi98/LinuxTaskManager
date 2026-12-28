# RAM və performans

Plan 2026-12-28-də icra olunub. Kompüter: Intel Alder Lake UHD, Mesa 26.3, 12 nüvə, KDE Wayland,
ekran miqyası 1.2.

## Nəticə

| Səhifə | Əvvəl (RSS) | İndi (RSS) | Fərq |
|---|---|---|---|
| Processes | 111.5 MB | 61.1 MB | −50 MB (−45%) |
| Performance | 107.5 MB | 58.5 MB | −49 MB (−46%) |

- Hər rəqəm iki ölçmənin ortasıdır: release versiyası, boş ayar qovluğu, 40 saniyə.
- Real App history faylı ilə, 80 saniyədən sonra (bir ölçmə): 111.7 → 61.1 MB.
- Proqramın öz yaddaşı (Anonymous, Processes) 31 MB-dan 20 MB-a düşüb.
- Binary 50.9 MB-dan 39.2 MB-a.
- Qazancın çoxu kitabxana səhifələridir, kernel onları ehtiyac olanda onsuz da boşalda bilirdi.
- CPU dəyişməyib: Processes təxminən 1.5%, Performance 30–36% (bir nüvənin).

## Edilənlər

- **Bənd 1.** **OpenGL yalnız lazım olanda yüklənir** (əsas qazanc, təxminən 37 MB). `vendor/gpui_renderer_wgpu`,
  izahı oradakı `CHANGES.md`-də. `renderer` ssenarisi hər iki yolu X11 və Wayland-da yoxlayır.
- **Bənd 2.** **LTO** (`Cargo.toml`). Qiyməti: bir sətirlik dəyişiklikdən sonra release yığımı 20 saniyə əvəzinə
  **4 dəqiqə 10 saniyə** çəkir, tam yığım təxminən 7 dəqiqə.
- **Bənd 3.** **Yalnız seçilmiş dilin tərcüməsi saxlanır** (`src/lang.rs`).
- **Bənd 4.** **Qrafik tarixçəsi yalnız qrafiklərin oxuduğunu saxlayır** (`src/monitor.rs`).
- **Bənd 5.** **glibc iki arena ilə işləyir** (`src/main.rs`).
- **Bənd 7.** **`/proc/PID/status` hər 5-ci sample-da oxunur** (`src/sampler.rs`). "Peak working set" sütununda qısa
  sıçrayış 5 sample-a qədər gec görünə bilər. CPU qazancı ayrıca ölçülməyib.

`tools/check/all.sh`: `ALL OK`.

## Yoxlanmayıb

- NVIDIA və ya başqa drayver, virtual maşın, yalnız proqram Vulkan-ı olan kompüter.
- GPU-nun itib qayıtması (məsələn yuxu rejimindən sonra). Kod dəyişib, sınamaq üçün yol yoxdur.
- 37 MB rəqəmi Mesa-ya aiddir.

## Açıq qalan

### Bənd 6. Performance səhifəsinin CPU-su

Profil edilib (gdb ilə 300 nümunə, görünməz masaüstündə, 84-ü məşğul):

| Mərhələ | Məşğul nümunələrin payı |
|---|---|
| Çəkmə (paint), bunun içində qrafiklər | 45% (qrafiklər təxminən 20%) |
| Elementləri qurmaq və yerləşdirmək (`request_layout`) | 30% |
| GPU-ya göndərmə | 19% |
| Prepaint | 10% |

- Faizlər üst-üstə düşür, cəmi 100 etməli deyil.
- Səbəb: hər kadrda (60 fps) qrafik üçün bütün pəncərə, yan menyu və göstəricilər daxil, yenidən qurulur.
- Pəncərə yığılanda animasiya dayanır: CPU 28–32%-dən 1.4%-ə düşür.
- **Mümkün həll:** yan menyu, kartlar və göstəriciləri ayrıca keşlənən view etmək (`AnyView::cached`).
  `shell.rs` və `performance.rs`-də böyük refaktordur, qazancı sınanmayıb.

## Ehtiyacda

- `gpui-kit` yenilənəndə Cargo yamağın istifadə olunmadığını yaza bilər. Onda `CHANGES.md`-yə baxmaq lazımdır.
- LTO-nun yığım vaxtı narahat edərsə: `Cargo.toml`-dakı iki sətri silib `release.yml`-də
  `CARGO_PROFILE_RELEASE_LTO=fat` və `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1` təyin etmək olar. Dərc olunan
  paketlər qazancı saxlayır, lokal yığım sürətli olur, amma lokal surət təxminən 7 MB artıq yer tutur.

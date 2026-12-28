# RAM və performans: görüləcək işlər

Ölçmə tarixi 2026-12-28, commit `d81d86d`. Kompüter: Intel Alder Lake UHD, Mesa 26.3, 12 nüvə,
KDE Wayland, ekran miqyası 1.2, təxminən 310 proses. Layihənin koduna toxunulmayıb: dəyişikliklər
kənar surətdə prototip kimi sınanıb.

## Nəticə

| Səhifə | Hazırda (RSS) | Prototipdə (RSS) | Fərq |
|---|---|---|---|
| Processes | 111.8 MB | 66.8 MB | −45 MB (−40%) |
| Performance | 107.8 MB | 64.4 MB | −43 MB (−40%) |

- Prototipə 1, 2, 4 və 5-ci bəndlər daxil idi. 3-cü bənd ayrıca ölçülüb və təxminən 1 MB də verir.
- Gözlənilən yekun Processes səhifəsində təxminən **66 MB**-dır (hesablama, birlikdə ölçülməyib).
- CPU istifadəsi dəyişmədi.
- Qazancın böyük hissəsi fayldan yüklənən kitabxanalardır. Kernel onları ehtiyac olanda onsuz da boşalda bilir.
  Proqramın öz yaddaşı (Anonymous) 31 MB-dan 22 MB-a düşdü.
- PSS başqa proqramların eyni kitabxanaları işlətməsindən asılıdır: əvvəlki versiyada 84 ilə 107 MB arasında
  dəyişdi. Ona görə əsas rəqəm kimi RSS götürülüb.

**Ölçmə üsulu.** Release versiyası ayrıca ayar qovluğu ilə açılıb, ən azı 30 saniyədən sonra
`/proc/PID/smaps_rollup` oxunub. CPU `/proc/PID/stat`-dan, bir nüvənin faizi ilə.

## Bəndlər (qazanca görə)

### 1. OpenGL-i yalnız lazım olanda yüklə: −37 MB (ölçülüb)

- **Səbəb.** `gpui_renderer_wgpu` həmişə `VULKAN | GL` backend-lərinin ikisini də açır. Proqram Vulkan ilə
  çəkir, amma GL üçün EGL, `libgallium` və `libLLVM` yenə yaddaşa gəlir (bu kompüterdə LLVM təkbaşına 24 MB PSS-ə qədər).
- **Dəyişiklik.** Əvvəl yalnız Vulkan instance yarat. Alınmasa `VULKAN | GL` ilə yenidən yarat və səthi (surface)
  də yeni instance-dən qur. "Alınmadı" sayılmalıdır: adapter yoxdur, səth konfiqurasiya olunmur, **və ya
  yalnız proqram (CPU) adapteri var**. Yoxsa aparat GL-i olan kompüter lavapipe-ə düşər.
- **Yer.** `wgpu_context.rs` (`instance`) və `wgpu_renderer.rs` (`WgpuRenderer::new` və cihaz bərpasındakı ikinci çağırış).
- **Qiyməti.** Bu kitabxana kodudur: ya `[patch.crates-io]` ilə surətini saxlamaq (hər `gpui-kit` yeniləməsində
  yenidən yoxlamaq), ya da upstream-ə PR göndərmək lazımdır.
- **Risk.** Ən böyük risk budur. Prototip GL-i tamam söndürmüşdü, ehtiyat yolu **yazılmayıb və sınanmayıb**.
- **Yoxlama.** Vulkan söndürülmüş halda (məsələn mövcud olmayan `VK_DRIVER_FILES` ilə) pəncərə GL ilə açılmalıdır.
  X11 və Wayland, Graph summary pəncərəsi, mümkünsə NVIDIA və virtual maşın.
- `__EGL_VENDOR_LIBRARY_FILENAMES` mühit dəyişəni ilə qısa yol getmək olmaz: ehtiyat yolu itir və proqramdan
  açılan digər proqramlar da onu miras alır.
- Rəqəm Intel + Mesa üçündür. Başqa drayverdə fərqli olacaq.

### 2. Release profilində LTO: −7 MB (ölçülüb)

- **Dəyişiklik.** `Cargo.toml`, `[profile.release]`: `lto = "fat"`, `codegen-units = 1`.
- **Nəticə.** Binary 50.9 MB → 39.2 MB, RSS 74 → 67 MB.
- **Qiyməti.** Tam yığım təxminən 6 dəqiqədən 7 dəqiqəyə uzandı. Kiçik dəyişiklikdən sonrakı təkrar yığım
  LTO-suz 20 saniyədir. LTO ilə hər dəfə bütün proqram yenidən optimallaşdırıldığından bir neçə dəqiqə
  çəkəcəyi gözlənilir (ölçülməyib). Hər işin sonunda `cargo build --release` edildiyi üçün bu hiss olunacaq.
- **Alternativ.** `Cargo.toml`-a toxunma, `release.yml`-də `CARGO_PROFILE_RELEASE_LTO=fat` və
  `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1` təyin et (prototip məhz bunlarla yığılıb). Dərc olunan paketlər
  −7 MB alır və lokal yığım sürətli qalır, amma özünüz yığdığınız surət bu qazancı almır.
- **Risk.** Aşağı. `panic = "abort"` əlavə etmə: fon axınındakı xəta bütün proqramı bağlayar.

### 3. Yalnız seçilmiş dilin tərcüməsini saxla: −1.3 MB (ölçülüb)

- **Səbəb.** İngilis dilində işləyəndə də 20 kataloqun hamısı oxunur və heç vaxt boşaldılmır:
  - `src/windows.rs` `lang::every("Task Manager")` çağırır;
  - `src/lang.rs`-də `Components::available_locales` hər dil üçün `catalog()` çağırır,
    `messages_for_locale` də həmçinin.
- **Dəyişiklik.** `available_locales` kataloqu oxumadan kodları qaytarsın. `messages_for_locale` və `every`
  JSON-u müvəqqəti oxusun və yalnız lazım olan sətirləri saxlasın. `every` bütün başlıqları qaytarmağa
  davam etməlidir: KWin pəncərəni onlarla tanıyır.
- **Nəticə.** Anonymous 23.1 → 21.8 MB (hər biri iki ölçmənin ortası).
- **Yoxlama.** `lang` testləri, dili ayarlardan dəyişmək, komponent menyularının tərcüməsi, başqa dildə tray və "minimize to tray".

### 4. Qrafik tarixçəsində artıq nüsxələri saxlama: −0.7 MB (ölçülüb, 99 proqramla)

- **Səbəb.** `Monitor::show` (`src/monitor.rs`) son 65 saniyənin hər sample-ını saxlayır və yalnız proses
  siyahısını atır. `history` (App history), `windows`, `held` və `power_trends` də hər nüsxədə qalır.
- **Dəyişiklik.** Bu dörd sahəni də tarixçəyə yazmazdan əvvəl çıxar. Qrafiklər onları oxumur.
  Ctrl basılı olanda yığılan `waiting` siyahısındakı köhnə sample-lar üçün də eyni şeyi et.
- **Nəticə.** Anonymous 23.1 → 22.4 MB. 3-cü bəndlə birlikdə 20.9 MB.
- App history böyüdükcə (ən çox 1000 proqram) qazanc artır. Təxminən 6 MB-a qədər ola bilər (hesablama, ölçülməyib).

### 5. İstəyə bağlı: glibc arena sayını məhdudlaşdır: −1 MB (ölçülüb)

- **Dəyişiklik.** `main`-in əvvəlində, axınlar yaranmazdan qabaq `mallopt(M_ARENA_MAX, 2)`.
  Mühit dəyişəni deyil, ona görə açılan proqramlara keçmir.
- Qazanc ölçmə səs-küyünə yaxındır. Ayrıca bir iş kimi dəyməz.

## Performans (CPU)

Burada prototiplə sübut olunmuş qazanc yoxdur.

### 6. Performance səhifəsini profil et

- Açıq olanda bir nüvənin **31–33%-ni** işlədir, Processes səhifəsi isə 1.5%.
- Səhifəni quran kod (`PerformancePage::render`) kadr başına cəmi 0.3 ms-dir, yəni təxminən 2%.
  Qalanı ondan kənardadır (layout, çəkmə, ekrana vermə). Hansının baha olduğu məlum deyil.
- **Addım.** `perf` qurub baxmaq (bu kompüterdə yoxdur). Namizəd: dəyişməyən hissələri (yan kartlar,
  göstəricilər) ayrıca keşlənən view etmək, hər kadrda yalnız qrafiki yeniləmək.
- Pəncərə gizli və ya başqa pəncərənin arxasında olanda animasiyanın dayanıb-dayanmadığını da yoxlamaq.
- Qrafiklər 60 fps qalmalıdır.

### 7. `/proc/PID/status`-u hər sample-da oxuma

- Bir sample 8–9 ms çəkir (saniyədə bir dəfə). `status` yalnız "Peak working set" sütunu üçün oxunur
  (`src/sampler.rs`, `procs`), sütun isə əvvəlcədən gizlidir.
- **Gözlənilən.** Sample başına təxminən 2 ms (Python ilə ayrıca oxuma ölçməsindən hesablanıb).
- **Dəyişiklik.** Hər 5-ci sample-da oxu, arada son qiyməti saxla: `peak = max(saxlanan, working_set)`.
  İlk dəfə görünən proses üçün dərhal oxu, yoxsa başlanğıc qiyməti səhv olar.
- **Risk.** Qısa sıçrayış sütunda 5 sample-a qədər gec görünə bilər.

## Dəyməyən və ya əlimizdə olmayan

- **GPU yaddaşı** RSS-ə düşmür, amma inteqrə qrafikdə sistem RAM-ından gedir: 720×480-də 58 MB,
  1440×800-də 87 MB, 1920×1080-də 129 MB (hər biri bir ölçmə). Pəncərə ölçüsü ilə böyüyür, deməli
  əsasən kadr buferləridir və bizim koddan idarə olunmur. 1-ci bənd burada təxminən 4 MB azaldır.
- **İkonlar.** `AllAssets` 1830 ikon daxil edir, cəmi 0.7 MB. İstifadə olunmayanlar yaddaşa demək olar ki, gəlmir.
- **Axınlar.** 35 axın var, əksəriyyəti yatır. Azaltmaqdan nəzərəçarpan RAM qazancı gözlənilmir (ölçülməyib).

## Hər bənddən sonra

- `tools/check/all.sh` `ALL OK` ilə bitməlidir. Prototiplər bu yoxlamadan **keçirilməyib**, yalnız açılıb ölçülüb.
- RAM-ı eyni üsulla yenidən ölç. `/tmp`-dən işə salma: o RAM diskidir, binary swap-a çıxıb rəqəmləri korlayır.

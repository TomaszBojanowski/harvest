# Makiety Harvest

Sześć ekranów w jasnym motywie (jeden w ciemnym), 1200×800 px. Pliki `.html` otwierają się w przeglądarce, obok leżą zrzuty `.png`. Makiety są rysunkiem docelowego wyglądu — w kodzie **nie przenosimy z nich żadnego CSS**; każdy element ma odpowiednik w libadwaita (patrz tabela w PLAN.md 5.1). Makieta pokazuje, co ma być na ekranie i w jakim układzie; libadwaita decyduje, jak to wygląda.

## 01 — Okno główne (`01-okno-glowne`)

| Element na makiecie | Widżet | Odstępstwo |
|---|---|---|
| Całe okno | `AdwApplicationWindow` → `AdwToolbarView` (góra: header bar, dół: pasek akcji w stylu `raised`) | |
| Pasek nagłówka: menu ☰, przełącznik Import · Zmień nazwy · Dziennik, tytuł z podtytułem, kontrolki okna | `AdwHeaderBar`; przełącznik to `AdwInlineViewSwitcher` powiązany z `AdwViewStack`; tytuł `AdwWindowTitle` (title = etykieta karty, subtitle = „186 zdjęć, 4 filmy · 3 sesje · 21,4 GB”) | |
| Boczny panel z sekcjami „Karty i aparaty” i „Miejsce docelowe”, na dole „Ustawienia” | `AdwOverlaySplitView` (sidebar) z `AdwSidebar`; sekcje jako `AdwSidebarSection`, pozycje jako `AdwSidebarItem` z ikoną, tytułem i podtytułem | „Ustawienia” w menu ☰, nie w panelu bocznym (D15). Podtytuł karty bez typu („SDXC”): GIO go nie podaje |
| Zaznaczony wiersz „LUMIX” | zaznaczenie w `AdwSidebar` | |
| Nagłówek sesji: checkbox, data, zakres godzin i liczby, pole „Sesja” po prawej | nagłówek sekcji `GtkListView` (`header-factory`): `AdwWrapBox` z `GtkCheckButton` (stan zbiorczy: zaznaczone / częściowo / nie), `GtkLabel` z klasą `.title-3` (data, rok tylko inny niż bieżący) i `GtkLabel` z klasą `.dimmed` (godziny, liczby ujęć — D29, rozmiar); po prawej `GtkEntry` z `placeholder-text` „Nazwa sesji…” i podpowiedziami (`GtkEntryCompletion` lub `AdwWrapBox` z chipami pod spodem) | `AdwWrapBox` zamiast poziomego `GtkBox`: przy 360 px godziny i liczby schodzą pod datę |
| Siatka miniatur 6 w rzędzie, proporcja 3:2, zaokrąglone rogi | `GtkListView` z nagłówkami sesji (`header-factory`); wiersz to rząd kafelków przeliczany przy zmianie szerokości, własny widżet o wysokości liczonej z szerokości, z kafelkami z puli tylko wtedy, gdy GTK go pokazuje (D31); kafelek: `.card` → `GtkOverlay` → `GtkPicture` (content-fit cover) + nakładki | lista rzędów zamiast `GtkGridView`, który nie ma nagłówków sekcji (D17) |
| Obwódka w kolorze akcentu + okrągły znacznik przy zaznaczonych | znacznik jako `GtkCheckButton` z klasą `.selection-mode` w prawym dolnym rogu overlay, bez własnych kliknięć: kliknięcie i przeciągnięcie przyjmuje cały kafelek (D30); odznaczone ujęcie ma miniaturę z `opacity` 0,5 (godzina, plakietka i pole w pełni widoczne); stan zaznaczenia trzymany przez program, nie przez model zaznaczenia listy | bez obwódki: obwódki w kolorze akcentu nie da się zrobić bez własnego CSS; zaznaczenie pokazuje pole wyboru i przygaszenie odznaczonych. Pole w prawym dolnym rogu, nie w lewym górnym: przy 360 px zasłaniało plakietkę (D20) |
| Podpis z godziną w lewym dolnym rogu | `GtkLabel` w `GtkBox` z klasą `.osd` w overlay; format godziny według D32 (w trybie 12 h bez AM/PM) | kwadratowe rogi: zaokrąglona „pigułka” wymaga własnego CSS (`.osd` z `.toolbar` ma odstęp 12 px, za duży na kafelek przy 360 px) |
| Etykieta „MP4 · 0:42” w prawym górnym rogu filmów | `GtkLabel` z klasą `.caption` w `GtkBox` z klasą `.osd` | jak podpis z godziną |
| Wyszarzona grupa „Już zaimportowane” z zieloną plakietką | kafelki z przygaszonym obrazem przez właściwość `opacity` widżetu (bez CSS), plakietka to `GtkLabel` z klasą `.success` w nagłówku grupy | |
| Kafelek „+85 więcej” | nie jest osobnym widżetem — w kodzie lista pokazuje wszystkie zdjęcia; kafelek na makiecie to skrót rysunkowy | |
| Dolny pasek: „Zaznaczono 141 plików · 16,1 GB · na dysku 718 GB wolne”, przycisk „Importuj 141 plików” | `GtkActionBar` wewnątrz `AdwToolbarView` (bottom), widoczny przy ujęciach źródła; tekst liczy pliki zaznaczonych ujęć (D29) i zmienia się na żywo; przyciski „Zaznacz wszystko” i „Odznacz wszystko” (D30); przycisk „Importuj” z klasami `.suggested-action .pill` (Ctrl+I), otwiera panel importu | Dochodzą „Zaznacz wszystko” i „Odznacz wszystko” (D30). W oknie do 600 sp przycisk mówi tylko „Importuj…”, a zamiast tamtych dwóch, obok tekstu, jeden `GtkMenuButton` z ikoną `edit-select-all-symbolic`, podpowiedzią i nazwą dla czytnika ekranu „Zaznaczenie”, z menu „Zaznacz wszystko” (Ctrl+A) i „Odznacz wszystko” (Ctrl+Shift+A). Etykiety przycisków się nie zawijają |

## 02 — Panel importu (`02-panel-importu`)

Wysuwany z prawej, przyciemnia okno. Pokazuje tylko to, co zmienia się przy konkretnym imporcie.

| Element | Widżet |
|---|---|
| Panel | `AdwOverlaySplitView` z `sidebar-position = end`, `collapsed = true` → wysuwany jako nakładka; przy szerokości < 900 px zamiast tego `AdwBottomSheet` |
| Nagłówek „Import 141 plików · 16,1 GB” z przyciskiem zamknięcia | `AdwHeaderBar` wewnątrz panelu |
| Grupy „Miejsce docelowe”, „Nazwy sesji”, „Po skopiowaniu” | `AdwPreferencesGroup` z tytułem, zawartość w `.boxed-list` |
| Wiersz „Katalog ~/Obrazy · 718 GB wolne, wystarczy”, przycisk „Zmień…” | `AdwActionRow` z `subtitle` (ścieżka i miejsce, z zapasem D36), w sufiksie `GtkButton` |
| Chipy presetów „Rok / data”, „Sesja”, „Licznik”, „Własny…” | `AdwToggleGroup`; w panelu do 420 sp krótsze etykiety „Data” i „Własny” (`AdwBreakpointBin`) |
| Pole wzorca + „Podgląd: `2026/2026-10-25 Hel — spacer plażą/P1021394.JPG` · lista tokenów” | `AdwEntryRow` z czcionką `monospace`; podgląd jako `GtkLabel` `.caption .dimmed` z odnośnikiem w tekście, który otwiera listę tokenów w `AdwAlertDialog` |
| Wiersze sesji z polem nazwy | `AdwEntryRow` (tytuł = dzień i zakres godzin, tekst = nazwa) |
| „Ostatnie: Hel — spacer plażą · Gdynia — port · …” | `AdwWrapBox` z `GtkButton` `.pill .small` |
| Przełączniki „Wyślij do Immicha”, „Wysuń kartę” | `AdwSwitchRow` |
| Szara notka pod przełącznikami | `GtkLabel` `.caption .dimmed` jako ostatni wiersz grupy (dozwolone od libadwaita 1.8) |
| Żółte ostrzeżenie „1 plik ma 0 bajtów” | `AdwBanner` (revealed = true, bez przycisku) — lub `GtkBox` z klasą `.warning` i ikoną `dialog-warning-symbolic` |
| Stopka „Ok. 3 min przy 95 MB/s”, Anuluj, „Rozpocznij import” | `GtkActionBar`; przycisk `.suggested-action .pill`; w panelu do 420 sp szacowany czas przechodzi nad stopkę |

Przełączniki „Wyślij do Immicha” i „Wysuń kartę” oraz ich notka pojawią się razem z tymi funkcjami (M4, M5): przełącznik, który nic nie robi, wprowadzałby w błąd. Z notki zostaje zdanie o weryfikacji kopii.

## 03 — Postęp (`03-postep`)

Zastępuje siatkę w `AdwViewStack` (strona „progress”), nie jest dialogiem — użytkownik może przeglądać inne karty w pasku.

| Element | Widżet |
|---|---|
| Karta na środku | `AdwClamp` (maximum-size 720) → `GtkBox` z klasą `.card` i paddingiem 24 |
| „Kopiowanie i weryfikacja · plik 87 z 141 · zostało ok. 1 min 10 s” | `GtkLabel` `.title-2` + dwa `.dimmed` |
| Pasek postępu z „9,9 GB z 16,1 GB · 62 %” | `GtkProgressBar` (bez tekstu w środku), podpisy pod spodem `.caption` |
| Cztery liczby: szybkość, zweryfikowanych, błędów, w kolejce do Immicha | `GtkBox` poziomy, każdy to `GtkBox` pionowy: `GtkLabel` `.title-1` + `.caption .dimmed` |
| Bieżący plik z czterema etapami: Odczyt, Zapis, Sprawdzenie, Gotowe | wiersz: ikona `image-x-generic-symbolic`, nazwa `monospace`, strzałka, ścieżka docelowa `.dimmed`; etapy jako `GtkBox` z kropkami — kropka to `GtkImage` z `media-record-symbolic`, klasy `.success` (gotowe) / `.accent` (bieżący) / `.dimmed` (następne), stan także w nazwie dla czytnika; odczyt i zapis idą razem, więc ich kropki zmieniają się razem. Odstępstwo od makiety: prosty język, bez „.part”, „fsync” i „suma” (D42) |
| Lista ostatnich plików | `GtkListBox` `.boxed-list`, wiersze `AdwActionRow`: ikona `object-select-symbolic` `.success` (w Adwaita nie ma `emblem-ok-symbolic`) lub `document-open-recent-symbolic` `.dimmed`, tytuł = nazwa pliku, podtytuł = stan („zweryfikowany”). Odstępstwo od makiety: suma SHA-1 w podpowiedzi wiersza i w opisie dla czytnika ekranu; pełne sumy w bazie dla dziennika (D42) |
| Notka o wznawianiu + „Anuluj po bieżącym pliku” | `GtkLabel` `.caption .dimmed` + `GtkButton` |

## 04 — Podsumowanie i bramka (`04-podsumowanie`)

| Element | Widżet |
|---|---|
| Nagłówek z zieloną ikoną i „140 plików skopiowanych i zweryfikowanych” | `AdwStatusPage` w trybie kompaktowym (`.compact`) z ikoną `emblem-ok-symbolic` — lub ręcznie `GtkImage` 40 px `.success` + `GtkLabel` `.title-2` + `.dimmed` |
| Pięć liczb w jednym rzędzie | `GtkBox` `.card`, pięć `GtkBox` pionowych rozdzielonych `GtkSeparator`; liczba `.title-1`, podpis `.caption .dimmed`; „1 ostrzeżenie” z klasą `.warning` |
| Immich: „Wysyłanie 128 z 140 · 12 serwer już miał · 11 MB/s” + pasek | `AdwPreferencesGroup` „Immich” → `.card` z `GtkLabel` i `GtkProgressBar` |
| Lista „Ostrzeżenia i pominięte” | `GtkListBox` `.boxed-list`, `AdwActionRow`: ikona `dialog-warning-symbolic` `.warning` / `emblem-default-symbolic` `.dimmed`, tytuł = nazwa pliku, podtytuł = powód, sufiks = podpowiedź |
| Przyciski „Otwórz w Plikach”, „Pokaż dziennik”, „Wysuń kartę” | `GtkBox` z `GtkButton`; „Wysuń kartę” odsunięty na prawo |
| Karta bramki po prawej: tytuł „Zwolnij miejsce na karcie”, cztery warunki ze znacznikami, nieaktywny przycisk „Usuń 140 plików z karty”, wyjaśnienie | `GtkBox` pionowy `.card` szerokości 360; warunki to `GtkBox` poziome: `GtkImage` 20 px w kółku (`emblem-ok-symbolic` `.success`, `dialog-warning-symbolic` `.warning`, `content-loading-symbolic` `.dimmed`) + `GtkLabel`; przycisk `GtkButton` `.destructive-action .pill` z `sensitive = false` i `tooltip-text` = powód blokady; wyjaśnienie `.caption .dimmed` |
| Po kliknięciu aktywnego przycisku | `AdwAlertDialog` z `destructive` appearance, treść: liczba plików i rozmiar |

## 05 — Zmień nazwy (`05-zmien-nazwy`)

| Element | Widżet |
|---|---|
| Lewy panel 380 px z grupami „Pliki”, „Wzorzec nazwy”, „Więcej opcji” | `AdwOverlaySplitView` (sidebar po lewej, zawsze widoczny ≥ 1000 px) → `AdwPreferencesPage` z `AdwPreferencesGroup` |
| „Katalog · ~/Obrazy/2024/Rower — Kaszuby · Zmień…” | `AdwActionRow` z `GtkButton` w sufiksie |
| „Z podkatalogami” | `AdwSwitchRow` |
| „Typy: Zdjęcia · Filmy · Wszystko” | `AdwActionRow` z `AdwToggleGroup` w sufiksie |
| Presety: Data i godzina · Data, sesja, licznik · **Do pokazu slajdów (Kdenlive)** · Oryginalna z aparatu · Własny… | `AdwToggleGroup` z zawijaniem (w `AdwWrapBox`) |
| Pole wzorca + „Przykład: 2024-08-17_073012_0001.jpg · lista tokenów” | `AdwEntryRow` monospace + `GtkLabel` `.caption` |
| Szara notka o presecie Kdenlive (zegary, HEIC) | `GtkLabel` `.caption .dimmed` z marginesem, bez własnego tła (na makiecie tło jest tylko rysunkowe) |
| „Uporządkuj też katalogi” | `AdwSwitchRow` |
| „Więcej opcji → licznik, znajdź i zamień, rozszerzenia” | `AdwActionRow` z `activatable = true` i ikoną `go-next-symbolic`, otwiera `AdwNavigationPage` (w `AdwNavigationView` panelu) z resztą opcji |
| Tabela: miniatura, obecna nazwa, →, nowa nazwa, data wykonania, uwagi | `GtkColumnView` z pięcioma `GtkColumnViewColumn`; nowa nazwa pogrubiona; kolumna uwag z `GtkLabel` `.caption` w plakietce (klasy `.success` / `.warning` / `.error` / `.dimmed`); wiersze z ostrzeżeniem i błędem dostają klasę przez `AdwCssClassBinding` (1.10) lub ręcznie |
| Dolny pasek: ostrzeżenie „1 plik bez daty EXIF…”, „312 do zmiany · zawartość plików nietknięta”, przycisk „Zmień nazwy 312 plików” | `GtkActionBar`: ikona `dialog-warning-symbolic` `.warning` + `GtkLabel`; przycisk `.suggested-action .pill`, `sensitive = false` gdy jest konflikt |
| „Cofnij ostatnią zmianę” w pasku nagłówka | `GtkButton` `.flat` w `AdwHeaderBar`; po wykonaniu zmiany dodatkowo `AdwToast` z akcją „Cofnij” |

## 06 — Okno główne, ciemny motyw (`06-okno-glowne-ciemny`)

To samo co 01. W kodzie nic nie trzeba robić: libadwaita przełącza motyw sama (`AdwStyleManager`, `color-scheme = default`). Makieta służy tylko do sprawdzenia, czy pole zaznaczenia i plakietki są czytelne na ciemnym tle — w ciemnym motywie libadwaita sama rozjaśnia kolor akcentu.

## Czego na makietach nie ma, a ma być w programie

- Sesja „Bez daty” na końcu listy: ujęcia bez żadnego czasu, także bez daty pliku.
- Pusty stan (brak karty): `AdwStatusPage` z ikoną `media-flash-symbolic`, tytuł „Włóż kartę z aparatu”, opis „Harvest wykryje ją automatycznie. Możesz też wybrać katalog.”, przycisk „Wybierz katalog…”.
- Dziennik (trzecia zakładka): `GtkListBox` `.boxed-list` z `AdwExpanderRow` na każdy import (tytuł = data i źródło, podtytuł = liczba plików i wynik), w środku lista plików z błędami.
- Ustawienia: `AdwPreferencesDialog` ze stronami „Ogólne” (katalog, wzorce, presety, próg sesji, licznik), „Immich” (serwer, klucz, album, auto), „Po imporcie” (wysuwanie, usuwanie dopiero po Immichu, szablon .xmp).
- Skróty: `AdwShortcutsDialog` z `shortcuts-dialog.ui` — Ctrl+I import, Ctrl+A zaznacz wszystko, Ctrl+Shift+A odznacz, Ctrl+E wysuń kartę, Ctrl+Z cofnij zmianę nazw, Ctrl+, ustawienia; na liście ujęć strzałki, Home/End, PgUp/PgDn, Spacja (ujęcie), Shift+Spacja (zakres od ostatnio przełączonego), Ctrl+Spacja (sesja).
- Okno „O programie”: `AdwAboutDialog` z `other-apps-title` „Inne programy autora” → Kadr; pozostałe programy dojdą, gdy dostaną identyfikator AppStream.
- Wąskie okno (< 900 px): boczny panel chowa się (`AdwOverlaySplitView` collapsed, przycisk w nagłówku), panel importu staje się `AdwBottomSheet`; przy 360 px 3 kafelki w rzędzie.

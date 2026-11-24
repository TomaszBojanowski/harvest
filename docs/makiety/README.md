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
| Dolny pasek: „Zaznaczono 141 plików · 16,1 GB · na dysku 718 GB wolne”, przycisk „Importuj 141 plików” | `GtkActionBar` wewnątrz `AdwToolbarView` (bottom), widoczny przy ujęciach źródła; tekst liczy pliki zaznaczonych ujęć (D29) i zmienia się na żywo; przyciski „Zaznacz wszystko” i „Odznacz wszystko” (D30); przycisk „Importuj” z klasami `.suggested-action .pill` (Ctrl+I), otwiera panel importu | Dochodzą „Zaznacz wszystko” i „Odznacz wszystko” (D30). W oknie do 600 sp przycisk mówi tylko „Importuj…”, a zamiast tamtych dwóch, obok tekstu, jeden `GtkMenuButton` z ikoną `edit-select-all-symbolic`, podpowiedzią i nazwą dla czytnika ekranu „Zaznaczenie”, z menu „Zaznacz wszystko” (Ctrl+A) i „Odznacz wszystko” (Ctrl+Shift+A). Etykiety przycisków się nie zawijają. Tekst paska w oknie do 600 sp to w jednej linii tylko liczba plików i rozmiar („5 plików · 17,8 kB”), bez wolnego miejsca |

## 02 — Panel importu (`02-panel-importu`)

Wysuwany z prawej, przyciemnia okno. Pokazuje tylko to, co zmienia się przy konkretnym imporcie.

| Element | Widżet |
|---|---|
| Panel | `AdwOverlaySplitView` z `sidebar-position = end`, `collapsed = true` → wysuwany jako nakładka; przy szerokości < 900 px zamiast tego `AdwBottomSheet` |
| Nagłówek „Import 141 plików · 16,1 GB” z przyciskiem zamknięcia | `AdwHeaderBar` wewnątrz panelu |
| Grupy „Miejsce docelowe”, „Nazwy sesji”, „Po skopiowaniu” | `AdwPreferencesGroup` z tytułem, zawartość w `.boxed-list` |
| Wiersz „Katalog ~/Obrazy · 718 GB wolne, wystarczy”, przycisk „Zmień…” | `AdwActionRow` z `subtitle` (ścieżka i miejsce, z zapasem D36), w sufiksie `GtkButton` |
| Chipy presetów | `AdwToggleGroup` z etykietami „Data”, „Sesja”, „Licznik”, „Własny” przy każdej szerokości |
| Pole wzorca + „Podgląd: `2026/2026-10-25 Hel — spacer plażą/P1021394.JPG` · lista tokenów” | `AdwEntryRow` z czcionką `monospace`; podgląd jako `GtkLabel` `.caption .dimmed`; obok w `AdwWrapBox` osobny `GtkLabel` z odnośnikiem „lista tokenów”, który przy wąskim oknie przechodzi w całości do nowej linii i otwiera listę w `AdwAlertDialog` |
| Wiersze sesji z polem nazwy | `AdwPreferencesRow`: tytuł (dzień i zakres godzin) jako `GtkLabel`, pod nim `GtkEntry` z podpowiedzią „Nazwa (opcjonalnie)”, a gdy wzorzec ma `{session}`, „Nazwa (wymagana przez ten wzorzec)”; dla czytnika ekranu pole ma nazwę z tytułu (`labelled-by`) |
| „Ostatnie: Hel — spacer plażą · Gdynia — port · …” | `AdwWrapBox` ze zwykłymi `GtkButton` z etykietą `.caption` (libadwaita nie ma klasy `.small`); kliknięcie wstawia nazwę do pierwszej sesji bez nazwy |
| Przełączniki „Wyślij do Immicha”, „Wysuń kartę” | `AdwSwitchRow` |
| Szara notka pod przełącznikami | `GtkLabel` `.caption .dimmed` jako ostatni wiersz grupy (dozwolone od libadwaita 1.8) |
| Żółte ostrzeżenie „1 plik ma 0 bajtów” | `AdwBanner` bez przycisku, ukryty, gdy takich plików nie ma |
| Stopka „Szacowany czas: 3 min”, Anuluj, „Rozpocznij import” | `GtkActionBar`; przycisk `.suggested-action .pill`; czas bez prędkości (D41); w panelu do 420 sp przechodzi nad stopkę |

Przełączniki „Wyślij do Immicha” i „Wysuń kartę” oraz ich notka pojawią się razem z tymi funkcjami (M4, M5): przełącznik, który nic nie robi, wprowadzałby w błąd. Z notki zostaje zdanie o weryfikacji kopii.

## 03 — Postęp (`03-postep`)

Zastępuje siatkę w `GtkStack` źródła (strona „progress”), nie jest dialogiem — można przeglądać inne karty w panelu bocznym.

| Element | Widżet |
|---|---|
| Karta na środku | `AdwClamp` (maximum-size 720) → `GtkBox` z klasą `.card` i paddingiem 24 |
| „Kopiowanie i weryfikacja · plik 87 z 141 · zostało ok. 1 min 10 s” | `GtkLabel` `.title-2` + dwa `.dimmed` |
| Pasek postępu z „9,9 GB z 16,1 GB · 62 %” | `GtkProgressBar` (bez tekstu w środku), podpisy pod spodem `.caption` |
| Liczby: szybkość, zweryfikowanych, błędów (w kolejce do Immicha od M4) | `AdwWrapBox`, każda to `GtkBox` pionowy: `GtkLabel` `.title-1` + `.caption .dimmed` |
| Bieżący plik z czterema etapami: Odczyt, Zapis, Sprawdzenie, Gotowe | wiersz: ikona `image-x-generic-symbolic`, nazwa `monospace`, strzałka, ścieżka docelowa `.dimmed`; etapy jako `GtkBox` z kropkami — kropka to `GtkImage` z `media-record-symbolic`, klasy `.success` (gotowe) / `.accent` (bieżący) / `.dimmed` (następne), stan także w nazwie dla czytnika; odczyt i zapis idą razem, więc ich kropki zmieniają się razem. Odstępstwo od makiety: prosty język, bez „.part”, „fsync” i „suma” (D42); na stronie do 600 sp etapy dwa na dwa (`GtkBox` pionowy par, `GtkSizeGroup` wyrównuje kolumny) |
| Lista ostatnich plików | `GtkListBox` `.boxed-list`, wiersze `AdwActionRow`: ikona `object-select-symbolic` `.success` (w Adwaita nie ma `emblem-ok-symbolic`) lub `document-open-recent-symbolic` `.dimmed`, tytuł = nazwa pliku, podtytuł = stan („zweryfikowany”). Odstępstwo od makiety: suma SHA-1 w podpowiedzi wiersza i w opisie dla czytnika ekranu; pełne sumy w bazie dla dziennika (D42) |
| Notka o wznawianiu + „Anuluj po bieżącym pliku” | `GtkLabel` `.caption .dimmed` + `GtkButton`; na stronie do 600 sp przycisk stoi w `GtkActionBar` na dole, widoczny bez przewijania, a w szerszej w karcie |

## 04 — Podsumowanie i bramka (`04-podsumowanie`)

| Element | Widżet |
|---|---|
| Nagłówek z zieloną ikoną i „140 plików skopiowanych i zweryfikowanych” | `GtkImage` 40 px `object-select-symbolic` `.success` albo `dialog-warning-symbolic` `.warning` + `GtkLabel` `.title-2` + `.dimmed`. Odstępstwo od makiety (D44): przy błędach nagłówek „Skopiowano 263 z 310 plików”, a pod nim `GtkLabel` `.warning` „Nie udało się skopiować 47 plików”; po przerwaniu linia mówi, jak dokończyć import (po wyjęciu karty `.warning`, inaczej `.dimmed`) |
| Liczby w jednym rzędzie: zweryfikowane, już na dysku, ostrzeżenia, błędy, a po przerwaniu pozostałe | `AdwWrapBox` w `GtkBox` `.card`, bez separatorów, bo przy 360 px liczby przechodzą do drugiej linii; liczba `.title-1`, podpis `.caption .dimmed`; liczba ostrzeżeń i błędów większa od zera z klasą `.warning` |
| Immich: „Wysyłanie 128 z 140 · 12 serwer już miał · 11 MB/s” + pasek | `AdwPreferencesGroup` „Immich” → `.card` z `GtkLabel` i `GtkProgressBar` |
| Listy „Nie udało się skopiować”, „Ostrzeżenia” i „Pominięte”, każda tylko, gdy nie jest pusta | `AdwPreferencesGroup` z `GtkListBox` `.boxed-list`, `AdwActionRow`: ikona `dialog-warning-symbolic` `.warning` (błędy, ostrzeżenia) albo `action-unavailable-symbolic` `.dimmed` (pominięte), tytuł = nazwa pliku, podtytuł = powód prostym językiem, błąd systemu w podpowiedzi i w opisie dla czytnika. Odstępstwo od makiety: trzy listy zamiast jednej (D44) |
| Przyciski | „Gotowe”, a po przerwaniu także „Dokończ import” albo, gdy zostały tylko pliki nieodczytane z karty, „Spróbuj ponownie N plików” (D43), w `AdwWrapBox`. „Pokaż dziennik” dojdzie w M3, „Otwórz w Plikach” i „Wysuń kartę” w M5 |
| Karta bramki po prawej (od M5, do tego czasu jej nie ma; Immich od M4): tytuł „Zwolnij miejsce na karcie”, cztery warunki ze znacznikami, nieaktywny przycisk „Usuń 140 plików z karty”, wyjaśnienie | `GtkBox` pionowy `.card` szerokości 360; warunki to `GtkBox` poziome: `GtkImage` 20 px w kółku (`emblem-ok-symbolic` `.success`, `dialog-warning-symbolic` `.warning`, `content-loading-symbolic` `.dimmed`) + `GtkLabel`; przycisk `GtkButton` `.destructive-action .pill` z `sensitive = false` i `tooltip-text` = powód blokady; wyjaśnienie `.caption .dimmed` |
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

- Szablon metadanych w panelu importu: `AdwExpanderRow` z przełącznikiem i polami `AdwEntryRow` (autor, prawa autorskie, słowa kluczowe, miejsce, opis z `{session}`), do czasu okna Preferencji.
- Pytanie przy zamykaniu okna w trakcie importu (D38): `AdwAlertDialog` „Czy przerwać import?”, „Przerwij i zamknij” (`destructive`), „Kontynuuj import”.
- Niedokończony import przy ponownym pokazaniu źródła (D40): `AdwAlertDialog` „Czy dokończyć import z LUMIX?”, a przy innej zawartości „Zawartość karty LUMIX się zmieniła” z przyciskami „Dokończ N niezmienionych”, „Zakończ import”, „Nie teraz”.
- Sesja „Bez daty” na końcu listy: ujęcia bez żadnego czasu, także bez daty pliku.
- Pusty stan (brak karty): `AdwStatusPage` z ikoną `media-flash-symbolic`, tytuł „Włóż kartę z aparatu”, opis „Harvest wykryje ją automatycznie. Możesz też wybrać katalog.”, przycisk „Wybierz katalog…”.
- Dziennik (trzecia zakładka): `GtkListBox` `.boxed-list` z `AdwExpanderRow` na każdy import (tytuł = data i źródło, podtytuł = liczba plików i wynik), w środku lista plików z błędami.
- Ustawienia: `AdwPreferencesDialog` ze stronami „Ogólne” (katalog, wzorce, presety, próg sesji, licznik), „Immich” (serwer, klucz, album, auto), „Po imporcie” (wysuwanie, usuwanie dopiero po Immichu, szablon .xmp).
- Skróty: `AdwShortcutsDialog` z `shortcuts-dialog.ui` — Ctrl+I import, Ctrl+A zaznacz wszystko, Ctrl+Shift+A odznacz, Ctrl+E wysuń kartę, Ctrl+Z cofnij zmianę nazw, Ctrl+, ustawienia; na liście ujęć strzałki, Home/End, PgUp/PgDn, Spacja (ujęcie), Shift+Spacja (zakres od ostatnio przełączonego), Ctrl+Spacja (sesja).
- Okno „O programie”: `AdwAboutDialog` z `other-apps-title` „Inne programy autora” → Kadr; pozostałe programy dojdą, gdy dostaną identyfikator AppStream.
- Wąskie okno (< 900 px): boczny panel chowa się (`AdwOverlaySplitView` collapsed, przycisk w nagłówku), panel importu staje się `AdwBottomSheet`; przy 360 px 3 kafelki w rzędzie.

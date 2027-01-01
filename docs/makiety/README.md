# Makiety Harvest

Jedenaście makiet: 01–05 w jasnym motywie przy 1200×800 px, 06 to 01 w ciemnym, 07–11 w jasnym i ciemnym motywie przy 1200 i 360 px. Pliki `.html` otwierają się w przeglądarce, obok leżą zrzuty `.png`. Makiety są rysunkiem docelowego wyglądu — w kodzie **nie przenosimy z nich żadnego CSS**; każdy element ma odpowiednik w libadwaita (patrz tabela w PLAN.md 5.1). Makieta pokazuje, co ma być na ekranie i w jakim układzie; libadwaita decyduje, jak to wygląda.

## 01 — Okno główne (`01-okno-glowne`)

| Element na makiecie | Widżet | Odstępstwo |
|---|---|---|
| Całe okno | `AdwApplicationWindow` → `AdwOverlaySplitView`: panel boczny 320 sp i treść, każde w swoim `AdwToolbarView` (góra: header bar, dół treści: pasek akcji w stylu `raised`) | panel sięga od góry do dołu okna, a pasek nagłówka i dolny pasek są tylko nad i pod treścią, jednakowo we wszystkich widokach (D82) |
| Pasek nagłówka: menu ☰, przełącznik Import · Zmień nazwy · Dziennik, tytuł z podtytułem, kontrolki okna | `AdwHeaderBar`; na środku, w miejscu tytułu, `AdwViewSwitcher` (`policy` wide, ikona i napis) powiązany z `AdwViewStack`; menu ☰ po prawej, przed przyciskami okna. W oknie do 600 sp na środku jest `AdwWindowTitle` (title = etykieta karty, subtitle = „186 zdjęć, 4 filmy · 3 sesje · 21,4 GB”), a przełącznik na dole (`AdwViewSwitcherBar`) | przełącznik na środku treści i menu po prawej zamiast po lewej; w oknie szerszym niż 600 sp bez tytułu (D80, D82) |
| Boczny panel z sekcjami „Karty” (z telefonem „Karty i telefony”; D70, D106) i „Miejsce docelowe”, na dole „Preferencje” | `AdwOverlaySplitView` (sidebar) z `AdwHeaderBar` (tytuł „Harvest”, po lewej `GtkButton` `folder-open-symbolic` z podpowiedzią „Wybierz katalog…”) i `AdwSidebar`; sekcje jako `AdwSidebarSection`, pozycje jako `AdwSidebarItem` z ikoną, tytułem i podtytułem. Także w Dzienniku i w „Zmień nazwy” bez katalogu, bez zaznaczenia: kliknięte źródło otwiera Import | „Preferencje” w menu ☰, nie w panelu bocznym (D15). Podtytuł karty bez typu („SDXC”): GIO go nie podaje |
| Zaznaczony wiersz „LUMIX” | zaznaczenie w `AdwSidebar` | |
| Nagłówek sesji: checkbox, data, zakres godzin i liczby | nagłówek sekcji `GtkListView` (`header-factory`): `AdwWrapBox` z `GtkCheckButton` (stan zbiorczy: zaznaczone / częściowo / nie), `GtkLabel` z klasą `.title-3` (data, rok tylko inny niż bieżący) i `GtkLabel` z klasą `.dimmed` (godziny, liczby zdjęć i filmów, „3 już zaimportowane”, gdy część ujęć sesji jest już zaimportowana — D46; RAW i rozmiar w podpowiedzi i dla czytnika ekranu — D83) i `GtkLabel` `.success` „Już zaimportowane”, gdy wszystkie | `AdwWrapBox` zamiast poziomego `GtkBox`: przy 360 px godziny i liczby schodzą pod datę, a długa data z rokiem ma dwa wiersze; bez pola „Sesja”: nazwy sesji w panelu importu, makieta 02 (D24) |
| Siatka miniatur 6 w rzędzie, proporcja 3:2, zaokrąglone rogi | `GtkListView` z nagłówkami sesji (`header-factory`); wiersz to rząd kafelków przeliczany przy zmianie szerokości, własny widżet o wysokości liczonej z szerokości, z kafelkami z puli tylko wtedy, gdy GTK go pokazuje (D31); kafelek: `.card` → `GtkOverlay` → `GtkPicture` (content-fit cover) + nakładki | lista rzędów zamiast `GtkGridView`, który nie ma nagłówków sekcji (D17) |
| Obwódka w kolorze akcentu + okrągły znacznik przy zaznaczonych | znacznik jako `GtkCheckButton` z klasą `.selection-mode` w prawym dolnym rogu overlay, bez własnych kliknięć: kliknięcie i przeciągnięcie przyjmuje cały kafelek (D30); odznaczone ujęcie ma miniaturę z `opacity` 0,5 (godzina, plakietka i pole w pełni widoczne); stan zaznaczenia trzymany przez program, nie przez model zaznaczenia listy | bez obwódki: obwódki w kolorze akcentu nie da się zrobić bez własnego CSS; zaznaczenie pokazuje pole wyboru i przygaszenie odznaczonych. Pole w prawym dolnym rogu, nie w lewym górnym: przy 360 px zasłaniało plakietkę (D20) |
| Podpis z godziną w lewym dolnym rogu | `GtkLabel` w `GtkBox` z klasą `.osd` w overlay; format godziny według D32 (w trybie 12 h bez AM/PM) | kwadratowe rogi: zaokrąglona „pigułka” wymaga własnego CSS (`.osd` z `.toolbar` ma odstęp 12 px, za duży na kafelek przy 360 px) |
| Etykieta „MP4 · 0:42” w prawym górnym rogu filmów | `GtkLabel` z klasą `.caption` w `GtkBox` z klasą `.osd`: „▶ 0:42”, a „MP4”, gdy film nie ma długości | jak podpis z godziną; bez formatu pliku, który jest w podpowiedzi: przy 360 px zasłaniała go ikona „już zaimportowane” (D83) |
| Wyszarzona grupa „Już zaimportowane” z zieloną plakietką | ujęcie już zaimportowane (D46) ma w lewym górnym rogu `GtkBox` `.osd` z `GtkImage` `folder-download-symbolic` (D83, rola `Presentation`); odznaczone jest szare: kafelek rysuje się przez macierz kolorów w `snapshot` (luminancja jak filtr `grayscale` GTK), bez CSS, z przygaszeniem 0,5 jak każde odznaczone (D20); zaznaczone ręcznie ma kolory i ikonę. Podpowiedź kafelka i nazwa dla czytnika ekranu kończą się tym, co wiadomo: „Już zaimportowane: ~/Obrazy/…”, „Zaimportowane wcześniej, ale kopii … już nie ma”, „Brakuje RAW, na dysku jest tylko …” | bez osobnej grupy: już zaimportowane zostają w swoich sesjach i godzinach, a nagłówek sesji ma liczbę albo `.success` „Już zaimportowane” (D46) |
| Duży podgląd (nie ma na makiecie, D83) | Enter albo podwójne kliknięcie kafelka: `AdwDialog` 1080 × 766 z `AdwHeaderBar` (nazwa pliku, pod nią data jak w tabeli zmiany nazw i rozmiar, po lewej `GtkCheckButton` `.selection-mode` z zaznaczeniem ujęcia) i `GtkPicture` (content-fit scale-down); gdy odczyt trwa, `AdwSpinner`, gdy pliku nie da się pokazać, `AdwStatusPage` „Brak podglądu”. ← i → przechodzą dalej, Spacja zaznacza, Escape zamyka | bez przycisków poprzednie i następne |
| Kafelek „+85 więcej” | nie jest osobnym widżetem — w kodzie lista pokazuje wszystkie zdjęcia; kafelek na makiecie to skrót rysunkowy | |
| Ukryte już zaimportowane (nie ma na makiecie, D85) | `GtkLabel` `.caption .dimmed` pod listą, ten sam, który mówi o pominiętych plikach: „Ukryto 17 już zaimportowanych zdjęć i filmów.”; gdy nie ma nic nowego, `AdwStatusPage` `object-select-symbolic` „Wszystko jest już zaimportowane” z opisem, notką o pominiętych plikach i `GtkButton` `.pill` „Wyświetl” | sesja bez nowych ujęć znika cała, w pozostałych nagłówek liczy widoczne |
| Dolny pasek: „Zaznaczono 141 plików · 16,1 GB · wolne na dysku: 718 GB”, przycisk „Importuj 141 plików” | `GtkActionBar` wewnątrz `AdwToolbarView` (bottom), widoczny przy ujęciach źródła; tekst liczy pliki zaznaczonych ujęć (D29) i zmienia się na żywo; `GtkMenuButton` z `AdwButtonContent` (`edit-select-all-symbolic`, „Zaznaczenie”), menu w górę: „Zaznacz wszystko” (Ctrl+A), „Zaznacz tylko nowe” i „Odznacz wszystko” (Ctrl+Shift+A), a w drugiej grupie „Ukryj już zaimportowane” ze znacznikiem, gdy włączone (D85); przycisk „Importuj” z klasami `.suggested-action .pill` (Ctrl+I), otwiera panel importu | Dochodzi „Zaznaczenie” (D30, D48, D82), w oknie do 600 sp sama ikona z podpowiedzią. Tekst paska ma najwyżej dwie linie. W oknie do 600 sp przycisk mówi tylko „Importuj…”. Tekst paska w oknie do 600 sp to w jednej linii tylko liczba plików i rozmiar („5 plików · 17,8 kB”), bez wolnego miejsca |

## 02 — Panel importu (`02-panel-importu`)

Wysuwany z prawej, przyciemnia okno. Pokazuje tylko to, co zmienia się przy konkretnym imporcie.

| Element | Widżet |
|---|---|
| Panel | `AdwOverlaySplitView` z `sidebar-position = end`, `collapsed = true` → wysuwany jako nakładka; przy szerokości < 1000 px zamiast tego `AdwBottomSheet`, bez uchwytu, który przecinałby tytuł |
| Nagłówek „Import 141 plików · 16,1 GB” z przyciskiem zamknięcia | `AdwHeaderBar` wewnątrz panelu |
| Grupy „Miejsce docelowe”, „Nazwy sesji”, „Po skopiowaniu” | `AdwPreferencesGroup` z tytułem, zawartość w `.boxed-list` |
| Wiersz „Katalog ~/Obrazy · Wolne: 718 GB, wystarczy”, przycisk „Zmień…” | `AdwActionRow` z `subtitle` (ścieżka i miejsce, z zapasem D36), w sufiksie `GtkButton` |
| Chipy presetów | `AdwToggleGroup` z etykietami „Data”, „Sesja”, „Licznik”, „Własny” przy każdej szerokości |
| „Zapisane: Sesje rodzinne · Rok i miejsce” | `AdwPreferencesRow`, widoczny tylko, gdy są zapisane wzorce: podpis jako `GtkLabel` `.caption .dimmed`, pod nim `AdwWrapBox` z `GtkToggleButton` na wzorzec z nazwą jako etykietą `.caption` (skracana po 24 znakach, wzorzec w podpowiedzi); wciśnięty jest ten, który jest w polu. Tylko wybór: dodawanie, zmiana i usuwanie w Preferencjach (D64) |
| Pole wzorca + „Podgląd: `2026/2026-10-25 Hel — spacer plażą/P1021394.JPG` · lista tokenów” | `AdwEntryRow` z czcionką `monospace`; podgląd jako `GtkLabel` `.caption .dimmed`; obok w `AdwWrapBox` osobny `GtkLabel` z odnośnikiem „lista tokenów”, który przy wąskim oknie przechodzi w całości do nowej linii i otwiera listę w `AdwAlertDialog` |
| Wiersze sesji z polem nazwy | `AdwPreferencesRow`: tytuł (dzień, rok tylko inny niż bieżący, i zakres godzin) jako `GtkLabel`, pod nim `GtkEntry` z podpowiedzią „Nazwa (opcjonalnie)”, a gdy wzorzec ma `{session}`, „Nazwa (wymagana przez ten wzorzec)”; dla czytnika ekranu pole ma nazwę z tytułu (`labelled-by`) |
| „Ostatnie: Hel — spacer plażą · Gdynia — port · …” | `AdwPreferencesRow`: podpis jako `GtkLabel` `.caption .dimmed`, pod nim `AdwWrapBox` ze zwykłymi `GtkButton` z etykietą `.caption` (libadwaita nie ma klasy `.small`); kliknięcie wstawia nazwę do pierwszej sesji bez nazwy, a gdy każda ją ma, do ostatniej. Nazwa z dniem swojej dawnej sesji, pisanym jak w Dzienniku albo jak `{date}`, ma na przycisku dzień sesji, do której trafi, a nazwy różniące się tylko dniem to jeden przycisk. Odstępstwo: na makiecie podpis stoi w wierszu z przyciskami, a wtedy następne wiersze zaczynają się bardziej z lewej niż pierwszy |
| „Dodaj metadane z szablonu” (nie ma na makiecie, D66) | `AdwSwitchRow` z podtytułem i w sufiksie `GtkButton` `.flat` `document-edit-symbolic` „Modyfikuj szablon”, który otwiera Preferencje na stronie „Metadane” |
| Przełączniki „Wyślij do Immicha”, „Wysuń kartę” | `AdwSwitchRow` w grupie „Po skopiowaniu”; „Wyślij do Immicha” tylko z ustawionym serwerem, z nazwą serwera w podtytule, „Wysuń kartę” tylko, gdy źródłem jest karta, z podtytułem, kiedy, a dla telefonu „Wysuń iPhone’a”; oba przy każdym otwarciu panelu jak w Preferencjach |
| Szara notka pod przełącznikami | `GtkLabel` `.caption .dimmed` jako ostatni wiersz grupy (dozwolone od libadwaita 1.8) |
| Żółte ostrzeżenie „1 plik ma 0 bajtów” i „1 plik ma nazwę spoza UTF-8…” | `AdwBanner` bez przycisku, oba teksty w jednym banerze, ukryty, gdy takich plików nie ma; o uszkodzonej karcie mówi tylko przy karcie, nie przy katalogu i iPhonie |
| Stopka „Szacowany czas: 3 min”, Anuluj, „Rozpocznij import” | `GtkActionBar`; przycisk `.suggested-action .pill`; czas bez prędkości (D41); w panelu do 420 sp przechodzi nad stopkę |

Z notki zostaje zdanie o weryfikacji kopii.

## 03 — Postęp (`03-postep`)

Zastępuje siatkę w `GtkStack` źródła (strona „progress”), nie jest dialogiem — można przeglądać inne karty w panelu bocznym.

Odstępstwo od makiety (D45): bez ramki, kolumna wyśrodkowana na tle okna. Liczby zmieniają się najwyżej 4 razy na sekundę, podgląd najwyżej raz na sekundę, pasek przy każdym raporcie silnika.

| Element | Widżet |
|---|---|
| Kolumna na środku | `AdwClamp` (maximum-size 480, `valign` center) → `GtkBox` pionowy, treść wyśrodkowana, bez `.card` |
| Podgląd ostatnio zweryfikowanego zdjęcia | `HarvestPreview`: miniatura 3:2 na `.card` (zaokrąglone rogi przez `overflow` hidden), z pamięci podręcznej miniatur, a gdy jej tam nie ma, z osadzonego podglądu albo pierwszej klatki zweryfikowanej kopii w katalogu docelowym, w wątku tła, i zapisana do pamięci podręcznej pod kluczem pliku z karty; karta nie jest czytana ponad odczyt importu. Zmiana najwyżej raz na sekundę i jedna naraz, z przenikaniem (`GtkStack`, crossfade 400 ms). Do pierwszego gotowego podglądu ikona `image-x-generic-symbolic` albo `video-x-generic-symbolic`, potem zostaje poprzednie zdjęcie. Nazwa pliku w podpowiedzi i w opisie dla czytnika |
| „244 z 310” | `GtkLabel` `.title-1 .numeric`; czytnik ekranu słyszy go przy 25, 50 i 75 % (`gtk_accessible_announce`), nie przy każdym pliku |
| „Importowanie z LUMIX” | `GtkLabel` `.dimmed` |
| Pasek postępu | `GtkProgressBar` z nazwą „Postęp importu”, wartością tekstową i opisem „3,1 GB z 4,0 GB” dla czytnika; GTK 4.24 nie przekazuje wartości tekstowej do AT-SPI (`Value.Text` jest puste), więc czytnik dostaje ją w opisie |
| „3,1 GB z 4,0 GB · zostało ok. 10 s” | `GtkLabel` `.dimmed .numeric`; prędkość („Szybkość: 92,5 MB/s”) w podpowiedzi i w opisie dla czytnika |
| Linia błędów, tylko gdy są: „3 pliki nie zostały skopiowane” | `GtkBox`: `GtkImage` `dialog-warning-symbolic` `.warning` + `GtkLabel` `.warning` |
| „Anuluj” | `GtkButton` `.pill` z podpowiedzią i opisem dla czytnika „Bieżący plik zostanie najpierw dokończony”; ma fokus na starcie. W oknie niższym niż 420 sp przechodzi do `GtkActionBar` na dole strony, z fokusem; przy 1200 i 360 px stoi w kolumnie, widoczny bez przewijania |

## 04 — Podsumowanie i bramka (`04-podsumowanie`)

| Element | Widżet |
|---|---|
| Kolumna na środku | `AdwClamp` (maximum-size 560, `valign` center), bez `.card`. Odstępstwo od makiety (D45) |
| Rząd zdjęć importu | do pięciu `HarvestPreview` (3:2, `.card`) w `GtkBox` homogeneous, równo rozłożonych z całego importu; miniatura z pamięci podręcznej albo z kopii, jak na ekranie postępu |
| Nagłówek „Zaimportowano 140 plików” | `GtkLabel` `.title-1`, wyśrodkowany, przy 1200 px w jednej linii; przy błędach „Skopiowano 263 z 310 plików”, po przerwaniu „Import przerwany: pozostało N plików”, gdy wszystko już było „N plików już na dysku”. Bez ikony. W oknie do 600 sp tytuł mówi to samo: „Import zakończony”, „Zakończono z błędami” albo „Import przerwany”, przy 360 px w całości |
| Podpis „Skopiowane i sprawdzone · LUMIX → ~/Obrazy · 16,1 GB · 2 min 51 s” | `AdwWrapBox` wyśrodkowany z częściami `GtkLabel` `.dimmed`, które przechodzą do nowej linii w całości, rozmiar skopiowanych plików i czas jako jedna część, żeby czas nie został sam; ścieżka docelowa za długa na linię jest skracana w środku, pełna w podpowiedzi. „Skopiowane i sprawdzone” tylko po udanym imporcie; czas tylko wtedy, gdy importu nie dokończono ani nie ponowiono po przerwie (D50) |
| „Zegar DC-S5M2 przesunięty o +00:01:30” (D79, poza makietą) | `GtkLabel` `.dimmed` pod liczbami, linia na aparat, tylko gdy zegar był poprawiony; tak samo w szczegółach w Dzienniku (07), a w podpowiedzi kafelka i w opisie dla czytnika to samo zdanie |
| Liczby | jedna linia `GtkLabel` tylko z tym, czego nie mówi nagłówek ani listy niżej, czyli „3 już na dysku”, gdy są takie pliki; pozostałe są w nagłówku, błędy i ostrzeżenia w listach. Bez rzędu wielkich cyfr. Odstępstwo od makiety (D45) |
| Linia o przerwanym imporcie | `GtkLabel`: po wyjęciu karty `.warning` „Karta LUMIX została wyjęta. Włóż ją i wybierz „Dokończ import”.”, po „Anuluj” `.dimmed` |
| Immich: „Wysyłanie 128 z 140 · 12 było już na serwerze · 11 MB/s” + pasek | `AdwPreferencesGroup` „Immich” jak w 08 |
| Listy „Nie udało się skopiować”, „Ostrzeżenia”, „Pominięte” i „Porzucone” (D50), każda tylko, gdy nie jest pusta | `AdwPreferencesGroup` z `GtkListBox` `.boxed-list`, `AdwActionRow`: ikona `dialog-warning-symbolic` `.warning` (błędy, ostrzeżenia) albo `action-unavailable-symbolic` `.dimmed` (pominięte, porzucone), tytuł = nazwa pliku, podtytuł = powód prostym językiem, błąd systemu w podpowiedzi i w opisie dla czytnika. Odstępstwo od makiety: osobne listy zamiast jednej (D44) |
| Przyciski | `.pill`, wyśrodkowane: „Gotowe”, a po przerwaniu także „Dokończ import” albo, gdy zostały tylko pliki nieodczytane z karty, „Ponów N plików” (D43), w `AdwWrapBox`; fokus na głównym. „Wysuń kartę” (`AdwButtonContent` z `media-eject-symbolic`), dopóki karta importu jest w czytniku, i „Otwórz w Plikach” |
| Karta bramki po prawej: tytuł „Zwolnij miejsce na karcie”, warunki ze znacznikami, nieaktywny przycisk „Usuń 140 plików z karty”, wyjaśnienie | według 09 (D56): otwarta bramka ma jeden wiersz, zamknięta tylko niespełnione warunki |
| Po kliknięciu aktywnego przycisku | `AdwAlertDialog` z `destructive` appearance, treść: liczba plików i rozmiar |

## 05 — Zmień nazwy (`05-zmien-nazwy`)

| Element | Widżet |
|---|---|
| Lewy panel 380 px z grupami „Pliki”, „Wzorzec nazwy”, „Więcej opcji” | `AdwNavigationView` z `AdwPreferencesPage` i `AdwPreferencesGroup` w panelu bocznym okna (320 sp, D82), w miejscu źródeł, gdy katalog jest otwarty; do 999 sp panel chowa się pod przyciskiem jak w Imporcie, do 600 sp `AdwBottomSheet` z przyciskiem w dolnym pasku |
| „Katalog · ~/Obrazy/2024/Rower — Kaszuby · Zmień…” | `AdwActionRow` z `GtkButton` w sufiksie; tytuł to ścieżka od `~`, podtytuł liczy zdjęcia i filmy („7 zdjęć i filmów”) |
| „Z podkatalogami” | `AdwSwitchRow` |
| „Typy: Zdjęcia · Filmy · Wszystko” | `AdwActionRow` z `AdwToggleGroup` w sufiksie |
| „Pominięto 14 innych plików.” | `GtkLabel` `.caption .dimmed` pod grupą „Pliki”; liczy pliki, które nie są zdjęciem ani filmem |
| Gotowe wzorce: Data i godzina · Data, sesja, licznik · **Do pokazu slajdów (Kdenlive)** · Oryginalna z aparatu · Własny… | `AdwComboRow` „Gotowy wzorzec” zamiast grupy przycisków (D60, makieta 10) |
| Pole wzorca + „Przykład: 2024-08-17_073012_0001.jpg · lista tokenów” | `AdwPreferencesRow` z podpisem `GtkLabel` `.caption .dimmed` „Wzorzec” nad `GtkTextView` `.inline .monospace`, zawijanym po znakach: długi wzorzec przechodzi do kolejnej linii przy każdej szerokości, Enter nie dzieli go na linie; pod grupą w `AdwWrapBox` `GtkLabel` `.caption .dimmed` z przykładem (albo z tym, czego we wzorcu brakuje) i `GtkLabel` z odnośnikiem „lista tokenów” do `AdwAlertDialog` z tokenami, `{exif:Klucz}` i modyfikatorami; wpisanie wzorca zmienia preset na „Własny”; przy „Oryginalna z aparatu” wiersz „Wzorzec”, odnośnik, „Uporządkuj też katalogi” i „Więcej opcji” są ukryte, bo nic wtedy nie zmieniają |
| Szara notka o presecie Kdenlive (zegary, HEIC) | `GtkLabel` `.caption .dimmed` z marginesem, bez własnego tła (na makiecie tło jest tylko rysunkowe); taka sama notka przy „Oryginalna z aparatu” |
| „Uporządkuj też katalogi” | `AdwSwitchRow`; włączony bierze z wzorca także katalogi (np. `{YYYY}/{date}/{name}{ext}`) względem wybranego katalogu: brakujące powstają, pliki tam idą, „Nowa nazwa” pokazuje ścieżkę; katalog ukryty albo poza wybranym to „Niedozwolona nazwa”. Nie jest zapamiętywany |
| „Więcej opcji → licznik, znajdź i zamień” | `AdwActionRow` z `activatable = true` i ikoną `go-next-symbolic`, otwiera `AdwNavigationPage` (w `AdwNavigationView` panelu) z resztą opcji; odstępstwo: opcji rozszerzeń nie ma, podtytuł „Licznik, znajdź i zamień” |
| Tabela: miniatura, bieżąca nazwa, →, nowa nazwa, data wykonania, uwagi | `GtkColumnView` `.data-table`: pole wyboru (`GtkCheckButton`), miniatura `HarvestPreview` 48 × 32, bieżąca nazwa, nowa nazwa (`.heading`), data wykonania („~” przy dacie z pliku; dzień ze skróconym miesiącem i godzina z sekundami według `clock-format`, D68), uwagi; kolumny nazw i daty sortują się po kliknięciu w nagłówek. Data i uwagi zawijają się, gdy kolumna nie ma miejsca, nazwy skracają się w środku. Zdjęcie i film z aparatu z poprawionym zegarem (D79, D81) mają datę poprawioną i uwagę `.dimmed` „Zegar DC-S5M2 przesunięty o +00:01:30”. Uwagi to `GtkButton` `.flat` z `AdwWrapBox`, w nim `GtkLabel` `.caption` na uwagę, każda z klasą swojego rodzaju `.dimmed` / `.warning` / `.error`; czytnik ekranu czyta je jako jeden tekst; kliknięcie zostawia tylko wiersze z uwagą tego rodzaju, nad tabelą `AdwBanner` z „Wyświetl wszystkie” | Bez kolumny „→”; klasę ma etykieta każdej uwagi, nie cały wiersz; zaznaczanie wszystkich Ctrl+A i Ctrl+Shift+A, bez pola wyboru w nagłówku |
| Dolny pasek: ostrzeżenie „1 plik bez daty EXIF…”, „312 do zmiany · zawartość plików nietknięta”, przycisk „Zmień nazwy 312 plików” | `GtkActionBar`: ikona `dialog-warning-symbolic` (`.error` przy konflikcie, `.warning` przy dacie z pliku, imporcie do tego katalogu albo usuwaniu z karty) + `GtkLabel` w jednej linii (`ellipsize`, cały tekst w podpowiedzi); `GtkLabel` `.dimmed .numeric` z samą liczbą „312 plików” (według 10), tylko gdy różni się od liczby na przycisku (D83); przycisk `.suggested-action .pill`, nieaktywny przy konflikcie i w trakcie importu do tego drzewa albo usuwania z karty, a gdy nie ma nic do zmiany, nieaktywny „Zmień nazwy” bez liczby. W trakcie: „Zmienianie nazw: 120 z 312” i przycisk `.pill` „Anuluj”, panel i tabela nieaktywne |
| „Cofnij ostatnią zmianę” w pasku nagłówka | `GtkButton` `edit-undo-symbolic` z podpowiedzią „Cofnij ostatnią zmianę nazw” w `AdwHeaderBar`, tylko na widoku „Zmień nazwy”, gdy jest co cofnąć; to samo Ctrl+Z; po wykonaniu zmiany `AdwToast` „Zmieniono nazwy 312 plików” z „Cofnij”, po cofnięciu `AdwToast` „Cofnięto zmianę nazw 312 plików” albo „Cofnięto 310 z 312 plików” z „Wyświetl”, które otwiera szczegóły w Dzienniku (D86); w trakcie importu do tego katalogu tylko `AdwToast` „Trwa import do tego katalogu”, a w trakcie usuwania „Trwa usuwanie plików z karty” |

## 06 — Okno główne, ciemny motyw (`06-okno-glowne-ciemny`)

To samo co 01. W kodzie nic nie trzeba robić: libadwaita przełącza motyw sama (`AdwStyleManager`, `color-scheme = default`). Makieta służy tylko do sprawdzenia, czy pole zaznaczenia i plakietki są czytelne na ciemnym tle — w ciemnym motywie libadwaita sama rozjaśnia kolor akcentu.

## 07 — Dziennik (`07-dziennik`)

Jeden plik dla obu motywów: `07-dziennik.html`, a ciemny po dopisaniu `#ciemny` do adresu (zrzuty `07-dziennik.png` i `07-dziennik-ciemny.png`). Sześć okien: lista importów, szczegóły importu i pusty stan, każde przy 1200 i 360 px. Styl D45: tło okna, bez ramek wokół listy (D50). Teksty bez słów „indeksowanie” i „kolekcja”.

| Element | Widżet |
|---|---|
| Strony „lista” i „szczegóły” | `AdwNavigationView` w stronie „Dziennik” `AdwViewStack`; bez własnego paska nagłówka: na stronie szczegółów pasek okna dostaje przy krawędzi treści przycisk powrotu (`AdwButtonContent`: `go-previous-symbolic`, „Dziennik”, w oknie do 600 sp sama strzałka; podpowiedź „Wstecz”) i zamiast przełącznika widoków (D80) tytuł „LUMIX · 25 listopada 2026, 14∶02”, w oknie do 600 sp „LUMIX · 25 lis 2026”; Alt+← i Escape wracają (robi to `AdwNavigationView`, fokus jest na stronie szczegółów) |
| Linia na górze tylko w trakcie przeglądania: „Przeglądanie zdjęć na dysku: 12 400 z ok. 41 000”; po zakończeniu znika | `GtkBox`: `AdwSpinner` + `GtkLabel` `.dimmed .numeric`; także nad pustym stanem (D49) |
| Kolumna listy | `AdwClampScrollable` (maximum-size 640) → `GtkListView` z klasą `.navigation-sidebar` (wiersze bez ramki), bez limitu wpisów |
| Nagłówki miesięcy „Listopad 2026” | nagłówki sekcji `GtkListView` (`header-factory`), `GtkLabel` `.heading` |
| Wiersz importu | `GtkGrid` (w poziomym `GtkBox` miniatura 3:2 obok zawijanego podpisu daje ostrzeżenie GTK o wysokości): `HarvestPreview` 48 × 32 (miniatura pliku z importu, a gdy kopii nie ma, ikona `image-x-generic-symbolic`), dwa `GtkLabel` (tytuł „LUMIX → ~/Obrazy”, podtytuł `.dimmed` „25 listopada, 14∶02 · 307 z 310 plików · 16,1 GB”), `go-next-symbolic` `.dimmed`; Enter i klik otwierają szczegóły |
| Pod podtytułem, w osobnej linii przy każdej szerokości, tylko to, co wymaga uwagi | `dialog-warning-symbolic` + `GtkLabel` `.warning` „3 pliki nie zostały skopiowane” |
| Na końcu wiersza przerwanego importu, gdy jego źródło jest dostępne | `GtkButton` `.pill` „Dokończ” (D51), nieaktywny w trakcie importu; wiersz łamie się jak `AdwWrapBox`, przy 360 px przycisk schodzi pod podtytuł |
| Szczegóły importu | ten sam widżet co podsumowanie (04, D45): miniatury, nagłówek „Skopiowano 307 z 310 plików”, podpis, linia liczb, listy |
| Grupy „Nie udało się skopiować”, „Ostrzeżenia”, „Pominięte”, „Porzucone” | `AdwPreferencesGroup` z `GtkListBox` `.boxed-list` jak w 04, z tymi samymi tekstami błędów (np. „Nie udało się odczytać pliku z karty”); „Porzucone” (pliki pominięte po zmianie zawartości karty i pozostawione przy „Porzuć resztę”, D40) z ikoną `action-unavailable-symbolic` `.dimmed`, nie jako błąd, z powodem z dziennika („Nie skopiowano: reszta porzucona”, „Plik na karcie zniknął albo się zmienił”); w Dzienniku plik po pliku, w podsumowaniu po imporcie pliki pozostawione przy zakończeniu jednym wierszem. Kopie przeniesione po imporcie nie są tu błędem |
| „Ponów 2 pliki” (w szczegółach importu przerwanego „Dokończ”), „Otwórz w Plikach” (D51) | `GtkButton` `.pill` (pierwszy `.suggested-action`) w `AdwWrapBox`; w trakcie importu pierwszy nieaktywny; bez źródła zamiast niego, pod liczbami, `GtkLabel` `.dimmed` „Włóż kartę LUMIX, żeby spróbować ponownie.”, „Włóż kartę LUMIX, żeby dokończyć import.” albo „Katalog „zdjęcia” jest niedostępny.”; przerwany import, którego karty nie ma, ma w tym samym `AdwWrapBox` też „Porzuć resztę” (D111), `GtkButton` `.pill`, nieaktywny w trakcie importu i usuwania |
| Pusty stan: „Dziennik jest pusty”, „Tutaj pojawią się importy i zmiany nazw.” | `AdwStatusPage` |
| Gdy bazy nie da się odczytać: „Nie można odczytać Dziennika: z bazy korzysta inny program” nad listą (poza makietą) | `AdwBanner` jak baner importu automatycznego w 01, z powodem; lista zostaje, jaka była, bez pustego stanu |

## 08 — Immich (`08-immich`)

Osiem okien, 1200 i 360 px; ciemny motyw po dopisaniu `#ciemny` do adresu, tak samo w 09–11 (zrzuty `….png` i `…-ciemny.png`).

| Element | Widżet |
|---|---|
| Strona „Immich” Preferencji, grupa „Serwer” | `AdwPreferencesPage` → `AdwPreferencesGroup`; „Adres serwera” `AdwEntryRow`, „Klucz API” `AdwPasswordEntryRow`, „Połączono · Immich 3.3.1 · konto Anna” `AdwActionRow` z `object-select-symbolic` `.success` w prefiksie (w trakcie sprawdzania `AdwSpinner`, przy błędzie `dialog-warning-symbolic` `.error`), niewidoczny, dopóki nic nie wiadomo; „Sprawdź połączenie” `AdwButtonRow`; pod grupą zdanie o bazie kluczy i uprawnieniach (`GtkLabel` `.caption .dimmed`). Pola mają przycisk „Zastosuj”; „Sprawdź połączenie” zapisuje oba. Odstępstwa: `emblem-ok-symbolic` nie ma w motywie Adwaita; zdanie nie wymienia uprawnień albumu, dopóki nie ma albumu |
| Błąd połączenia zamiast „Połączono” | `AdwActionRow`: `dialog-warning-symbolic` `.error` w prefiksie, tytuł = błąd, podtytuł = co zrobić; teksty w D52 i w tabeli błędów projektu |
| Grupa „Wysyłka”: „Wysyłaj automatycznie po imporcie”, „Album” | `AdwSwitchRow` z podtytułem; `AdwEntryRow` (tokeny `{session}`, `{date}`, `{YYYY}`, puste pole: bez albumu), zapisywany od razu; opis grupy mówi o tokenach i uprawnieniach klucza, a przy złej nazwie, co w niej jest złe (pole `.error`). Grupa nieaktywna bez serwera |
| „Łącz pary RAW+JPG w stosy” w grupie „Wysyłka” (nie ma na makiecie, D109) | `AdwSwitchRow` pod „Album”, domyślnie wyłączony; podtytuł mówi, że JPG jest na wierzchu i jakiego uprawnienia potrzebuje klucz |
| „Rozłącz” | `AdwButtonRow` `.destructive-action` w grupie bez tytułu |
| Grupa „Immich” w podsumowaniu: „Wysyłanie 128 z 140”, „12 było już na serwerze · 11 MB/s”, pasek | `AdwPreferencesGroup` → wiersz `GtkListBox` `.boxed-list` z dwoma `GtkLabel` i `GtkProgressBar`; po końcu `AdwActionRow` „Wysłano 128 plików”, „12 było już na serwerze”. Grupa jest pod listami i w szczegółach importu w Dzienniku |
| „3 pliki nie trafią do albumu, bo nazwa albumu jest pusta” (nie ma na makiecie) | `AdwActionRow` z `action-unavailable-symbolic` `.dimmed`, gdy album ma nazwę samej sesji, a sesja jej nie ma |
| „140 plików czeka na wysyłkę” z „Wyślij teraz” | `AdwActionRow` z powodem w podtytule (szczegół techniczny w podpowiedzi) i `GtkButton` w sufiksie (D55): „Wyślij teraz”, a gdy trzeba coś zmienić w Preferencjach, „Otwórz Preferencje”; bez przycisku, gdy czeka na koniec importu, zasilanie albo inną sieć, i gdy trwający przebieg wysyłki nie ma plików tego importu: wtedy podtytuł „Czeka w kolejce” (D78) |
| „3 pliki są w koszu Immicha” | `AdwActionRow` z `user-trash-symbolic` `.dimmed` w prefiksie (D54) |
| „3 pliki nie trafiły do albumu”, gdy reszta jest wysłana | `AdwActionRow` z powodem w podtytule i „Spróbuj ponownie” (`GtkButton`) w sufiksie |
| „3 pary RAW+JPG nie są w stosach” (nie ma na makiecie, D109), gdy reszta jest wysłana | jak wiersz o albumie: `AdwActionRow` z powodem w podtytule i „Spróbuj ponownie” |
| Linia „Wysyłanie do Immicha: 128 z 140” nad Dziennikiem | jak linia przeglądania w 07, osobno od niej: `AdwSpinner` + `GtkLabel` `.dimmed .numeric`; gdy wysyłka stoi, zamiast tego powód (import, oszczędzanie energii, sieć taryfowa, błąd) bez `AdwSpinner` |
| „12 plików czeka na wysyłkę” w wierszu importu | trzecia linia `GtkLabel` `.dimmed` pod podtytułem |
| „Wyślij N plików do Immicha” w szczegółach importu, którego plików nie wysłano ani nie ma w kolejce, gdy serwer jest ustawiony | `AdwButtonRow` w grupie „Immich” |
| Grupa „Nie wysłano” w szczegółach | jak „Nie udało się skopiować” w 07; „Spróbuj ponownie” w sufiksie wiersza grupy „Immich” |
| Powiadomienie o błędzie, który sam nie minie, gdy okno nie jest aktywne | `GNotification` „Wysyłka do Immicha zatrzymana” z tekstem błędu; jedno na błąd, wycofane, gdy wysyłka ruszy |
| „Wyślij do Immicha”, „Wysuń kartę” w panelu importu | grupa „Po skopiowaniu”, dwa `AdwSwitchRow`; „Wyślij do Immicha” tylko, gdy serwer jest ustawiony, z adresem w podtytule |

## 09 — Karta po imporcie (`09-karta`)

Dziesięć okien. Osiem warunków z D56 jest w logice i w testach; karta bramki pokazuje tylko to, co w tabeli. Karta bramki jest obok kolumny podsumowania tylko wtedy, gdy mieszczą się obie z przyciskami w jednym rzędzie (kolumna 560, szersza, gdy przyciski potrzebują więcej); przy 1200 px jest więc obok bez panelu bocznego, a z nim pod przyciskami (`GtkGrid` w `AdwBreakpointBin`).

| Element | Widżet |
|---|---|
| Karta bramki „Zwolnij miejsce na karcie” | `AdwPreferencesGroup` szerokości 360 po prawej stronie podsumowania, w oknie wąskim pod listami; ta sama w szczegółach importu w Dzienniku |
| Bramka otwarta: „Kopie sprawdzone”, „140 kopii w ~/Obrazy” | jeden `AdwActionRow`: `object-select-symbolic` `.success` w prefiksie, podtytuł = gdzie są kopie |
| Bramka zamknięta: „2 pliki nie zostały skopiowane”, „12 plików czeka na wysyłkę do Immicha” | `AdwActionRow` na każdy niespełniony warunek: `dialog-warning-symbolic` `.warning` w prefiksie, a przy czekaniu na wysyłkę `content-loading-symbolic` `.dimmed`, bo to zwykły stan (D83); plik, którego wysyłka się nie udała albo który jest w koszu serwera, sam nie pójdzie (D87), więc „1 pliku nie wysłano do Immicha” ma ostrzeżenie; tytuł = powód, bez nazwy warunku; podtytuł tylko tam, gdzie mówi coś więcej; spełnionych warunków nie ma |
| „Usuń 140 plików z karty” | `GtkButton` `.destructive-action .pill` na szerokość karty; w zamkniętej bramce `sensitive = false` i `tooltip-text` = pierwszy powód |
| Zdanie pod przyciskiem | `GtkLabel` `.caption .dimmed`: „Usunięte zostaną tylko pliki z tego importu. Kartę najlepiej formatować w aparacie.” albo „Przycisk będzie aktywny, gdy wszystkie warunki będą spełnione.” |
| Okno potwierdzenia | `AdwAlertDialog`: „Anuluj” (domyślny i `close`), „Usuń z karty” (`destructive`); linia „12 plików RAW zostanie na karcie.” tylko, gdy z pary importowano sam JPG (D57, D65) |
| „Usuwanie z karty: 60 z 140” | wiersz z `GtkLabel` i `GtkProgressBar` zamiast warunków, „Anuluj” zamiast przycisku usuwania; „Gotowe” i „Wysuń kartę” nieaktywne |
| Usuwanie zatrzymane | `AdwActionRow` z `dialog-warning-symbolic` `.warning`: przyczyna w tytule, „Usunięto 60 z 140 plików…” w podtytule, błąd systemu w podpowiedzi; wiersz zastępuje warunek, który mówi to samo. Po zmianie kopii jest jedyny, bez przycisku; po innych zatrzymaniach niżej „Kopie sprawdzone” i „Usuń pozostałe 80 plików z karty”. Serwer Immich, który przed usunięciem nie odpowiedział, czy ma pliki, albo brak klucza (D87): tak samo, z „Usunięto 0 z 140 plików.”; plik, którego na serwerze nie ma, jest w „Nie wysłano” z powodem „Nie ma go już na serwerze”, a bramka mówi „1 pliku nie wysłano do Immicha”. Bez przyczyny (po ponownym uruchomieniu) wiersz „Usunięto 60 z 140 plików” z `action-unavailable-symbolic` `.dimmed` |
| „1 plik zmienił się i zostanie na karcie” (nie ma na makiecie, D56) | `AdwActionRow` z `action-unavailable-symbolic` `.dimmed` w prefiksie; w oknie potwierdzenia linia `.dimmed`, w szczegółach usuniętego importu `GtkLabel` `.dimmed` pod datą |
| „Usunięto 140 plików z karty LUMIX” | po usunięciu `AdwActionRow` z `object-select-symbolic` `.success` i pod nim „Kartę najlepiej formatować w aparacie.”; `AdwToast` z tym samym tekstem |
| „Usunięto z karty 30 listopada, 18∶03” w szczegółach | `GtkLabel` `.success` pod podpisem |
| Wysunięcie karty w panelu bocznym | `GtkButton` `.flat` `media-eject-symbolic` w sufiksie `AdwSidebarItem`; po wysunięciu `AdwToast` „Kartę LUMIX można wyjąć”; nieaktywny w trakcie importu z niej i usuwania |
| Karta zajęta (nie ma na makiecie) | `AdwAlertDialog` „Karty LUMIX nie można wysunąć”, „Pliki są używane przez inny program: …” z nazwami z `GMountOperation` (w piaskownicy bez nazw), „Zamknij”; przy automatycznym wysuwaniu `AdwToast` |

## 10 — Zmień nazwy (`10-zmien-nazwy`)

Osiem okien, uzupełnia 05: okno wąskie, konflikty, więcej opcji, Dziennik i cofanie.

| Element | Widżet |
|---|---|
| „Gotowy wzorzec” | `AdwComboRow` w grupie „Wzorzec nazwy”, przy każdej szerokości (D60) |
| „Z podkatalogami”, „Usuń puste katalogi”, „Gotowy wzorzec” | zapamiętane z ostatniego użycia (D60) |
| Panel w oknie do 999 px i do 600 px | panel boczny okna zwinięty pod przyciskiem `sidebar-show-symbolic` w pasku nagłówka (D82); do 600 px `AdwBottomSheet`, otwierany przyciskiem `preferences-other-symbolic` w dolnym pasku |
| Lista zamiast tabeli przy 360 px | `GtkListView`: miniatura 48 × 32, stara nazwa `.dimmed`, nowa nazwa, uwagi jak w tabeli, bez przycisku; pole wyboru na końcu wiersza |
| „Więcej opcji” | `AdwNavigationPage` w panelu: „Licznik” (`AdwToggleGroup` „Ciągły · W katalogu · W dniu”, `AdwSpinRow` „Początek”, „Krok”, „Liczba cyfr”), „Znajdź i zamień” (dwa `AdwEntryRow`, `AdwSwitchRow`), „Katalogi” (`AdwSwitchRow`) |
| Dolny pasek | `GtkActionBar`: ostrzeżenie z `dialog-warning-symbolic` `.error` w jednej linii z podpowiedzią („2 pliki nie mogą dostać nowej nazwy. Odznacz je albo zmień wzorzec.”, przy 360 px „2 konflikty”), sama liczba „312 plików”, „Zmień nazwy 310 plików” `.suggested-action .pill` nieaktywny przy konflikcie; gdy nie ma nic do zmiany, nieaktywny „Zmień nazwy” bez liczby |
| Zmiana nazw w Dzienniku | wiersz jak import, z `document-edit-symbolic` zamiast miniatury, tytuł „Zmiana nazw w ~/Obrazy/2024”, podtytuł „30 listopada, 18:03 · 312 plików” (po cofnięciu „· cofnięta” albo „· cofnięta: 310 z 312”); Dziennik pokazuje zmiany wykonane i cofnięte, nie te, które się nie udały (pliki mają stare nazwy). Szczegóły: `AdwNavigationPage` z nagłówkiem `.title-1` „Zmieniono nazwy 312 plików”, podpis `.dimmed` „~/Obrazy/2024 · 30 listopada, 18:03”, `GtkListBox` `.boxed-list` z `AdwActionRow` (tytuł nowa nazwa, podtytuł stara) dla pierwszych 200 plików i „i jeszcze 112 plików”, po cofnięciu w części tylko pliki, które zostały z nowymi nazwami, a nad listą `GtkLabel` ze zdaniem dlaczego (D86); „Cofnij zmianę nazw” (`AdwButtonContent` z `edit-undo-symbolic`, tylko gdy zmiana nie jest cofnięta) i „Otwórz w Plikach” `.pill` (D63); tytuł okna to dzień zmiany, wstecz jak przy imporcie |
| Pusty stan | `AdwStatusPage` z „Wybierz katalog…”; cały widok (`GtkDropTarget` z `GdkFileList`) przyjmuje upuszczone katalogi i pliki: katalog otwiera się cały, pliki ze swoim wspólnym katalogiem, w tabeli tylko one. „Otwórz za pomocą” z Plików otwiera tu katalog pod katalogiem docelowym importu, a każdy inny, z `DCIM/` czy bez, do importu (D63); `MimeType` tylko `inode/directory` i typy kart (`x-content/image-dcf`, `x-content/video-dcf`), zdjęcia i filmy można upuścić na okno |
| Odczyt katalogu (nie ma na makiecie) | `AdwStatusPage` z `AdwSpinnerPaintable`, „Odczytywanie katalogu”, opis „120 z 312 plików” |
| Przerwana zmiana nazw przy starcie (nie ma na makiecie) | `AdwToast` „Przerwana zmiana nazw w katalogu Rower — Kaszuby została cofnięta”; gdy katalogu nie ma, „…zostanie cofnięta przy następnym uruchomieniu” |

## 11 — Preferencje (`11-preferencje`)

Osiem okien: strony „Ogólne”, „Nazwy”, „Metadane” i „Karta”, każda przy 1200 i 360 px; strona „Immich” jest na 08. Strony „Zmień nazwy” nie ma (D64).

| Element | Widżet | Odstępstwo |
|---|---|---|
| Okno | `AdwPreferencesDialog` z menu ☰ („Preferencje”, Ctrl+,), wyszukiwanie włączone; przełącznik stron, jego miejsce na dole przy 360 px i układ wąski są z okna | z pięcioma stronami przełącznik jest na dole także przy 1200 px: miejsce ustala okno |
| „Katalog · ~/Obrazy · Wolne: 718 GB · Zmień…” | `AdwActionRow` z `GtkButton` w sufiksie, jak w panelu importu | |
| „Nowa sesja po przerwie dłuższej niż” | `AdwSpinRow` 5–720 co 5, podtytuł „Minuty między kolejnymi ujęciami” | |
| „Zegar aparatu” (D79, poza makietą): „Przesunięcie dla DC-S5M2 · +00:00:00” | `AdwPreferencesGroup` z opisem i `AdwEntryRow` na każdy znany aparat: ze zdjęć z Dziennika, z pokazanego źródła i z przesunięciem, po nazwie; bez żadnego grupy nie ma. Zapis, którego nie da się odczytać, ma `.error`, a działa ostatni dobry | |
| „Importuj RAW” | `AdwSwitchRow` z podtytułem; pod wierszem w tej samej grupie `GtkLabel` `.caption .dimmed` „Sam RAW, bez JPG, jest importowany zawsze.”; wyłączony dopisuje do podpowiedzi kafelka pary (i do opisu dla czytnika) „RAW nie będzie importowany”, gdy RAW nie ma na dysku (D65) | |
| „Zdjęcia”, „Używaj osobnego wzorca dla filmów”, „Filmy” | `AdwEntryRow` `.monospace`, `AdwExpanderRow` z przełącznikiem i `AdwEntryRow` `.monospace` w środku; pod każdym polem wiersz podglądu jak w panelu importu (02), z przykładowym plikiem i następnym numerem licznika | tytuł w trybie rozkazującym (na makiecie „Osobny wzorzec dla filmów”); podgląd pod polem, nie pod grupą, bo każdy wzorzec ma swój |
| „Zapisane wzorce” | `AdwActionRow` na wzorzec z „Usuń” (`GtkButton` `.flat` `user-trash-symbolic`), kliknięcie wiersza ustawia wzorzec zdjęć; `AdwButtonRow` „Dodaj bieżący wzorzec” pyta o nazwę w `AdwAlertDialog` z `AdwEntryRow`; nazwa, która już jest, dostaje nowy wzorzec | pod tytułem grupy zdanie, co robi kliknięcie wzorca |
| „Następny numer”, „Liczba cyfr” | `AdwSpinRow`; przy numerze niższym niż już użyte `.warning` i podtytuł „Numery od 412 mogły być już użyte” (D67); w trakcie importu następny numer nieaktywny | |
| Szablon metadanych | `AdwSwitchRow` „Dodaj metadane z szablonu” i pięć `AdwEntryRow`: autor, prawa autorskie, słowa kluczowe, miejsce, opis (D66); przełącznik i ten z panelu importu to jedno ustawienie | tytuły pól „Słowa kluczowe, po przecinku” i „Opis, może zawierać {session}” |
| „Powiadamiaj, gdy okno nie jest na wierzchu” | `AdwSwitchRow` w grupie „Powiadomienia” na stronie „Ogólne” | |
| Strona „Karta” | grupy „Po imporcie” („Wysuwaj kartę automatycznie”, „Usuwaj dopiero po wysłaniu do Immicha”) i „Automatyzacja” („Importuj automatycznie po włożeniu karty”), trzy `AdwSwitchRow`; pod ostatnim `GtkLabel` `.caption .dimmed` o Ustawieniach systemu; „Usuwaj dopiero po wysłaniu do Immicha” nieaktywne bez serwera, z podtytułem „Wymaga połączenia z Immichem”, chyba że jest włączone (żeby dało się je wyłączyć) | podtytuł „Wysuwaj kartę automatycznie” mówi też, kiedy karta zostaje (D58) |

## Czego na makietach nie ma, a ma być w programie

- Automatyczny import, który nie ruszył (D59): `AdwBanner` nad ujęciami karty, „Import nie ruszył automatycznie. …” z powodem, bez przycisku; znika, gdy import karty ruszy albo karta zostanie wyjęta.
- Karta, która była w czytniku przed uruchomieniem programu (D77), przy włączonym imporcie automatycznym i z nowymi ujęciami: ten sam `AdwBanner`, „Nowe zdjęcia na karcie LUMIX” z przyciskiem „Importuj” (skrót działa: przycisk `AdwBanner` podkreśla literę); znika po starcie importu karty i po jej wyjęciu.
- Karta czekająca w kolejce na import automatyczny (D77): ten sam `AdwBanner`, „Czeka na koniec trwającego importu”, „Czeka na koniec trwającego usuwania”, „Czeka na koniec trwającej zmiany nazw” (D110) albo „Czeka na zamknięcie podsumowania importu”, bez przycisku; znika, gdy karta ma swoją kolej albo zostanie wyjęta. „Importuj”, „Dokończ” i „Ponów N plików” w trakcie zmiany nazw albo jej cofania nic nie zaczynają: `AdwToast` „Trwa zmiana nazw plików” (D110).
- Powiadomienia (§4.10): `GNotification` o końcu importu, usuwania i o wysuniętej karcie, gdy okno nie jest aktywne; kliknięcie pokazuje podsumowanie albo szczegóły importu w Dzienniku.
- Pytanie przy zamykaniu okna w trakcie importu (D38): `AdwAlertDialog` „Czy przerwać import?”, „Przerwij i zamknij” (`destructive`), „Kontynuuj import”.
- Niedokończony import przy ponownym pokazaniu źródła (D40): `AdwAlertDialog` „Czy dokończyć import z LUMIX?”, a przy innej zawartości „Zawartość karty LUMIX się zmieniła” z przyciskami „Dokończ N niezmienionych”, „Porzuć resztę”, „Nie teraz”. „Porzuć resztę” w Dzienniku, gdy karty nie ma (D111): `AdwAlertDialog` „Czy porzucić resztę tego importu?” z „Anuluj” (domyślny) i „Porzuć resztę” (`destructive-action`).
- iPhone na kablu (D93, D94, D99): w sekcji „Karty i telefony” (D106) `AdwSidebarItem` z ikoną `phone-symbolic` i nazwą telefonu, z przyciskiem wysuwania jak karta, z podpowiedzią „Wysuń iPhone’a”; telefon, którego plików nie udało się zamontować, ma tam `AdwSidebarItem` z `enabled` = false, ikoną `phone-symbolic` i podtytułem „Odblokuj, stuknij »Zaufaj«, podłącz znów”.
- Podsumowanie importu z iPhone'a (D96): bez karty bramki; pod szczegółami `GtkLabel` `.dimmed` „Nic nie jest usuwane z iPhone’a.”, a przycisk wysuwania mówi „Wysuń iPhone’a”; tak samo w szczegółach importu w Dzienniku.
- Live Photo (D97): kafelek zdjęcia z plakietką „LIVE” w prawym górnym rogu, jak „RAW+JPG”; film MOV nie ma osobnego kafelka.
- Sesja „Bez daty” na końcu listy: ujęcia bez żadnego czasu, także bez daty pliku.
- Pusty stan (brak karty): `AdwStatusPage` z ikoną `media-flash-symbolic`, tytuł „Włóż kartę aparatu”, opis „Aplikacja Harvest wykryje ją automatycznie. Można też wybrać katalog.”, przycisk „Wybierz katalog…”.
- Aparat na kablu w trybie PTP, inny niż iPhone: `AdwStatusPage` z ikoną `camera-photo-symbolic`, tytuł „Przełącz aparat na tryb dysku USB”, opis „Aplikacja Harvest nie może odczytać zdjęć przy tym połączeniu. Zmień tryb USB w aparacie albo włóż jego kartę do czytnika.”, bez przycisku; źródło wybrane na liście zajmuje jego miejsce.
- Skróty: `AdwShortcutsDialog` z `shortcuts-dialog.ui` — Ctrl+I import, Ctrl+A zaznacz wszystko, Ctrl+Shift+A odznacz, Ctrl+E wysuń kartę, Ctrl+Z cofnij zmianę nazw, Ctrl+, preferencje; na liście ujęć strzałki, Home/End, PgUp/PgDn, Spacja (ujęcie), Shift+Spacja (zakres od ostatnio przełączonego), Ctrl+Spacja (sesja).
- Okno „O programie”: `AdwAboutDialog`, bez sekcji innych programów autora.
- Wąskie okno (< 1000 px): boczny panel chowa się (`AdwOverlaySplitView` collapsed, przycisk w nagłówku), panel importu staje się `AdwBottomSheet`; przy 360 px 3 kafelki w rzędzie.

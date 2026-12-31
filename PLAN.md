# Harvest — plan projektu

Specyfikacja: jak aplikacja działa dziś i co jest w planie. Decyzje z datami są w `docs/DECYZJE.md`, a przebieg prac w historii gita.

Natywna aplikacja GNOME do importu zdjęć i filmów z kart SD aparatu.
Nazwa: **Harvest** (ID `me.bojanowski.Harvest`, binarka `harvest`, repozytorium `harvest`) — zbiory: po dniu w terenie zbierasz plony z karty do spichlerza (D11).

## 1. Zasady nadrzędne

1. **Plik nigdy nie jest modyfikowany.** Kopia na dysku jest bajt w bajt identyczna z plikiem na karcie. Żadnego zapisu metadanych do JPEG/MP4, żadnego obracania, żadnej konwersji. Powód: zdjęcia trafiają do Immicha, który deduplikuje po sumie pliku — zmieniony plik to duplikat. Zmiana nazwy lub przeniesienie pliku jest dozwolone, bo nie zmienia jego zawartości.
2. **Nic nie ginie po cichu.** Każdy problem (błąd odczytu, plik 0-bajtowy, niezgodna suma, brak miejsca) jest widoczny w oknie i w dzienniku importu.
3. **Karta jest czyszczona tylko wtedy, gdy na pewno nie ma czego stracić** (bramka w punkcie 4.8).
4. Szybkość i płynność: wszystkie operacje na plikach poza wątkiem interfejsu, interfejs nigdy się nie zawiesza.

## 2. Zakres

**W wersji 1:**
- karty SD w czytniku (nośnik zamontowany jako dysk z katalogiem `DCIM/`) oraz dowolny katalog wskazany ręcznie,
- zdjęcia JPEG i filmy MP4/MOV z Lumixa S5II (inne formaty obrazów kopiowane, jeśli są na karcie),
- pliki RAW (RW2 z Lumixa S5II) jako pełnoprawne zdjęcia: data z EXIF przez gexiv2, miniatura z osadzonego podglądu JPEG; para JPG+RW2 o tej samej nazwie bazowej to jedno ujęcie (4.2, D14),
- import do `~/Obrazy` według konfigurowalnego wzorca, weryfikacja kopii, pomijanie duplikatów, wysyłka do Immicha, opcjonalne usunięcie z karty,
- zmiana nazw plików już leżących na dysku (np. według daty wykonania zdjęcia) — tym samym silnikiem wzorców co import (punkt 4.11).

**W 0.8.0** (D93–D103): iPhone na kablu jako źródło. Pliki telefonu (`afc://UDID/`) czytane ścieżką gvfs-fuse, montowane przez Harvest; jego aparat PTP pomijany; tylko `DCIM`; Live Photo jako jedno ujęcie; bez plików `.AAE` i bez usuwania z telefonu; „Wysuń” odmontowuje afc; odłączenie telefonu w trakcie jak wyjęcie karty; Flatpak z `xdg-run/gvfs:ro`.

**W 0.9.0** (D108, D109):
- stosy RAW+JPG w Immichu;
- opis i słowa kluczowe z `.xmp` w Immichu.

**Później (poza wersją 1):**
- import z aparatu w trybie PTP i z telefonu z Androidem (MTP) przez gvfs,
- Flathub z Weblate,
- geotagowanie z GPX (gpxfoto; D107): położenie daje karta gpxcam w aparacie, a zdjęcia, które mają już GPS, Harvest by pomijał. Droga jest znana: Immich 3.4.2 i 4.0.1 czyta współrzędne (`exif:GPSLatitude`, `exif:GPSLongitude`) z pliku `.xmp` wysłanego ze zdjęciem, więc samo zdjęcie zostaje bez zmian.

**Świadomie poza zakresem:**
- autoobrót, konwersja do DNG, zapis metadanych do plików (łamią zasadę 1),
- raporty MHL i dowody w JSON-ie,
- synchronizacja numeracji RAW+JPEG.

## 3. Stos technologiczny

- Rust, gtk4-rs, libadwaita — jak w Kadrze (ten sam układ projektu i system budowania).
- **Wersja docelowa: GNOME 51 jako minimum** (GTK 4.24, libadwaita 1.10; D16); Flatpak na `org.gnome.Platform//51`. Crate'y `gtk4` 0.11.5 (cechy `gnome_50` i `v4_24`) i `libadwaita` 0.9.2 (`v1_10`).
- Metadane: własne wiązanie do gexiv2 0.16 skopiowane z Kadru (wspólny crate można wydzielić później).
- Filmy: data z atomu `mvhd` kontenera MP4/MOV (własny parser: czyta tylko nagłówki atomów w drodze do `moov`, bez crate'a do MP4), miniatura z pierwszej klatki przez GStreamer.
- Baza: SQLite (rusqlite) w katalogu danych aplikacji.
- Sumy: SHA-1 (ten sam skrót, którego Immich używa do deduplikacji).
- Wykrywanie nośników, wysuwanie: GIO (`GVolumeMonitor`, `g_mount_eject_with_operation`).
- Immich: klient HTTP (ureq), klucz API w keyringu przez Secret Service (crate oo7).
- Tłumaczenia: gettext, UI po angielsku, polski w `po/pl.po` w konwencji polskiego zespołu GNOME.

## 4. Funkcje — specyfikacja

### 4.1. Wykrywanie karty
Dwa mechanizmy, oba w wersji 1:
- **Uruchomienie przez system (GNOME → Ustawienia → Aplikacje → Domyślne aplikacje → Nośniki wymienne → „Zdjęcia”)**: plik `.desktop` deklaruje `MimeType=x-content/image-dcf;x-content/video-dcf;`, więc GNOME oferuje program jako akcję dla karty z `DCIM/` i uruchamia go z punktem montowania jako argumentem (`%U`). Program nie działa w tle; to użytkownik w ustawieniach systemu decyduje, czy ma się uruchamiać sam. Aparat w trybie PTP dostaje komunikat (D113).
- **Monitor woluminów GIO w otwartym programie**: `GVolumeMonitor` reaguje na zamontowanie nośnika z `DCIM/` i dodaje je jako źródło / przełącza na nie okno.
- Opcja **„Importuj automatycznie po włożeniu karty”** (domyślnie wyłączona): import tylko nowych ujęć rusza sam z ostatnimi ustawieniami, gdy nie trzeba o nic pytać (D59), niezależnie od tego, czy program uruchomił system, czy był już otwarty. iPhone'a ta opcja nie dotyczy: podłączenie telefonu nigdy nie zaczyna importu samo (D104).
- Karta włożona w trakcie importu albo usuwania czeka przy tej opcji w kolejce i rusza sama po końcu tej pracy: od razu, gdy praca skończyła się bez problemów, a inaczej po zamknięciu jej podsumowania. Okno zostaje przy trwającej pracy, karta ma baner, który mówi, na co czeka, a o końcu poprzedniej karty mówi wtedy powiadomienie w oknie z przyciskiem do jej szczegółów w Dzienniku. Tak samo czeka karta włożona w trakcie zmiany nazw albo jej cofania, a import zaczynany ręcznie wtedy nie rusza (D110). Kolejka jest tylko w pamięci (D74, D77).
- Karta, która była w czytniku przed uruchomieniem programu, nie importuje się sama; gdy ma nowe ujęcia, ma przy tej opcji baner z przyciskiem „Importuj” (D77).
- Bez pracy w tle i bez portalu Background — zamknięty program nic nie obserwuje; od tego jest mechanizm systemowy.
- Flatpak: `--filesystem=/run/media` i `--filesystem=/media`, inaczej karta będzie widoczna jako pusta (znany błąd gnome-photos na Flathubie).
- **iPhone na kablu** (D93–D95, D100, D101): źródłem są pliki telefonu, `afc://UDID/`, czytane ścieżką gvfs-fuse, tylko `DCIM`. Gdy GIO pokaże aparat Apple (`gphoto2://`) albo dokumenty aplikacji (`afc://UDID:3/`), Harvest sam montuje pliki telefonu; aparatu nie czyta nigdy, także gdy system uruchomi program dla niego. Nieudane montowanie (telefon zablokowany albo niezaufany) daje na liście źródeł nieaktywny wpis telefonu ze zdaniem, co zrobić. Flatpak: `--filesystem=xdg-run/gvfs:ro`.
- **Aparat na kablu** (D113): w trybie dysku USB, np. PC(Storage) w Lumixie, jest zwykłą kartą. Aparatu w trybie PTP, innego niż iPhone, program nie czyta: gdy system uruchomi Harvest dla niego albo użytkownik otworzy jego katalog, widok „Import” mówi, żeby przełączyć go na tryb dysku USB albo włożyć kartę do czytnika.
- Ręcznie: przycisk „Wybierz katalog…”.
- Obsługa kilku kart naraz: każda jako osobne źródło na liście. Sekcja listy nazywa się „Karty”, a z telefonem „Karty i telefony” (D70, D106).

### 4.2. Podgląd zawartości karty
- Miniatury z podglądu osadzonego w pliku (JPEG z Lumixa ma podgląd ok. 1920 px) — bez dekodowania pełnych plików; HEIC i PNG, które podglądu nie mają, dekodowane w całości; filmy z pierwszej klatki. Ujęcia w sesjach jako lista rzędów kafelków z nagłówkami sesji (D17).
- **Para RAW+JPG** (JPG i RW2 o tej samej nazwie bazowej w tym samym katalogu) to w siatce jeden kafelek z plakietką „RAW+JPG”, z miniaturą z JPG. Sam RAW ma miniaturę z osadzonego podglądu JPEG (exiv2), a gdy go brak — ikonę zastępczą. Import i zmiana nazw traktują parę razem.
- **Grupowanie w sesje po przerwach w czasie**: nowa grupa, gdy odstęp między kolejnymi ujęciami przekracza próg z Preferencji (5–720 min, domyślnie 90; D21, D64). Nagłówek grupy: data (rok tylko, gdy inny niż bieżący; D26), zakres godzin, liczba zdjęć i filmów oraz już zaimportowanych; RAW i rozmiar w podpowiedzi (D29, D83).
- **Live Photo** (D97): zdjęcie (HEIC, HEIF, JPG, JPEG) i film MOV o tej samej nazwie w tym samym katalogu to jeden kafelek z plakietką „LIVE”; film idzie za nazwą zdjęcia, z jego wzorcem, datą, licznikiem i przyrostkiem. Pliki `.AAE` nie są kopiowane (D98).
- **„Importuj RAW”** (Preferencje, domyślnie włączone, D65): wyłączone zostawia RAW każdej pary RAW+JPG na karcie, bez dogrywania do JPG leżącego na dysku; sam RAW bez JPG jest importowany zawsze.
- Zaznaczanie pojedynczo, grupami i wszystkiego: pole wyboru w rogu kafelka (D20), kliknięcie przełącza kafelek (D23), przeciągnięcie przez kafelki zaznacza albo odznacza zakres (D30).
- **Ujęcia już zaimportowane** rozpoznane po kluczu, a plik bez daty po treści (4.7, D46, D105): szara miniatura z ikoną w lewym górnym rogu, domyślnie odznaczone; pole wyboru zostaje, a zaznaczone ręcznie wraca do koloru i zachowuje ikonę. Klucz trafia, a kopii nie ma na miejscu: ujęcie zaznaczone, z podpowiedzią. Para RAW+JPG, z której na dysku jest tylko JPG: zaznaczona z podpowiedzią „brakuje RAW”; import dogrywa RAW, a JPG wychodzi jako duplikat, bez zapisu. Liczba już zaimportowanych jest w nagłówku sesji, nie w pasku. „Zaznacz wszystko” zaznacza też już zaimportowane, „Zaznacz tylko nowe” wraca do stanu po skanie (D48).
- Lista źródła otwiera się na pierwszej sesji z nowym ujęciem; starsze są wyżej (D83).
- **„Ukryj już zaimportowane”** (D85): przełącznik w menu „Zaznaczenie”, domyślnie wyłączony, wspólny dla wszystkich źródeł. Ukrywa ujęcia, których kopie są na miejscu; ukryte nie są zaznaczone i nie trafiają do importu, a podział na sesje się nie zmienia. Liczba ukrytych jest pod listą; gdy nie ma nic nowego, mówi to osobna strona z „Wyświetl”.
- **Duży podgląd** (D83): Enter albo podwójne kliknięcie pokazuje ujęcie w oknie dialogowym, z podglądu zapisanego w pliku (film: pierwsza klatka, bez odtwarzania); strzałki przechodzą dalej, Spacja zaznacza, Escape zamyka. Nie działa w trakcie importu z tego źródła.
- Pasek z **wolnym miejscem na karcie i na dysku docelowym** oraz łącznym rozmiarem zaznaczenia.

### 4.3. Nazwa sesji
- Token `{session}` we wzorcu.
- Pole nazwy sesji z podpowiedziami: ostatnio użyte nazwy, posortowane od najświeższej. Nazwa z dniem swojej dawnej sesji jest podpowiadana z dniem sesji, do której trafi, a nazwy różniące się tylko dniem to jedna podpowiedź.
- Każda grupa z 4.2 może dostać inną nazwę sesji.
- Gdy wzorzec używa `{session}`, a grupa nie ma nazwy — prośba o nazwę przed startem importu.

### 4.4. Wzorzec ścieżki i nazwy
- Jeden wzorzec na całą ścieżkę względem katalogu docelowego, osobno dla zdjęć i filmów (domyślnie ten sam).
- Tokeny: `{YYYY}` `{YY}` `{MM}` `{DD}` `{HH}` `{mm}` `{ss}`, `{date}` (= `{YYYY}-{MM}-{DD}`), `{session}`, `{camera}` (model), `{name}` (oryginalna nazwa bez rozszerzenia), `{ext}` (oryginalne rozszerzenie), `{counter}` (licznik ciągły, z wiodącymi zerami, liczba cyfr ustawialna), `{type}` (Photos/Videos).
- Domyślny wzorzec: `{YYYY}/{date}/{name}{ext}`.
- Podgląd na żywo: przykładowa ścieżka wynikowa dla zaznaczonego pliku.
- Zapisywane szablony (presety) wzorców.
- **Licznik ciągły**: nie zeruje się między importami; trzymany w bazie i rezerwowany w tej samej transakcji co plan importu. Preferencje pokazują go i zmieniają, także w dół, z ostrzeżeniem, i czytają z bazy; tam jest też liczba cyfr (D35, D67).
- Źródło daty: zdjęcia — EXIF `DateTimeOriginal` (+ `SubSecTimeOriginal`); filmy — `mvhd creation_time` (UTC) przeliczony na czas lokalny; awaryjnie czas modyfikacji pliku (oznaczone w podglądzie). Na kartach z exFAT/FAT czas modyfikacji jest przesunięty o strefę czasową (system plików nie zapisuje strefy; na karcie z Lumixa S5II +2 h względem EXIF), więc to tylko ostateczny fallback.
- **Korekta zegara aparatu** (D79): w Preferencjach przesunięcie dla modelu z EXIF, np. `+00:01:30`, dodawane do czasu zdjęć z tego aparatu w katalogach, nazwach, sesjach, podglądzie i nazwie albumu; plik i EXIF się nie zmieniają. Model filmu jest czytany z MP4 i MOV (D81): z `udta/PANA` Panasonica, z klucza `com.apple.quicktime.model` i z `udta/©mod`. Film bez modelu dostaje przy imporcie przesunięcie, gdy wszystko z modelem w źródle jest z jednego aparatu.
- Czas z daty pliku jest używany bez korekty. Na kartach exFAT może być przesunięty o różnicę strefy czasowej, więc plik bez daty w metadanych może trafić do innej sesji; jest oznaczony „~”. Korekta przesunięcia wejdzie, gdy pojawi się rzeczywista karta z takimi plikami (D27).
- Kolizja: ten sam plik docelowy o innej treści → przyrostek `-1`, `-2`…; o tej samej treści → traktowany jako duplikat.
- **Oczyszczanie nazw** działa zawsze, niezależnie od systemu plików celu: znaki niedozwolone na FAT oraz kropki i spacje na końcu nazw (D39).
- Numery licznika zarezerwowane przez przerwany import nie wracają do puli (D40).

### 4.5. Silnik kopiowania z weryfikacją
Dla każdego pliku:
1. **Jeden odczyt karty**: te same bajty idą do sumy SHA-1 i do `plik.part` w katalogu docelowym, potem `fsync`. Bez drugiego odczytu źródła, z jednym wyjątkiem opisanym niżej (D33).
2. **Odczyt kopii z dysku** z pominięciem pamięci podręcznej (`posix_fadvise(DONTNEED)`), suma SHA-1, porównanie z sumą z odczytu karty.
3. Zgodne → odtworzenie czasu modyfikacji z karty, `fsync`, `rename` bez nadpisywania, `fsync` tego samego otwartego pliku i katalogu; dopiero potem stan `verified`. Na FAT32 sam `fsync` katalogu po zmianie nazwy zostawiał plik 0 B (D39).
4. Niezgodne → jedna ponowna próba całego pliku; dalej niezgodne → błąd pliku, `.part` usunięty, wpis w dzienniku.

Oraz:
- **Kontrola wolnego miejsca przed pierwszym odczytem** — import się nie zaczyna, jeśli zaznaczenie się nie zmieści. Zapas: większa z wartości 1% rozmiaru tego, co import zapisze, i 100 MB; import, który nic nie zapisze, nie sprawdza miejsca (D36, D92).
- **Plik o tej samej nazwie i rozmiarze w miejscu docelowym** (wyjątek od jednego odczytu, D33): karta jest czytana tylko do sumy, bez `.part`, i porównana z sumą istniejącego pliku z odczytu (D37). Zgodne: duplikat, nic nie jest zapisywane. Niezgodne: drugi odczyt pliku z karty i zwykła kopia pod nazwą z przyrostkiem. Ponowny import karty, która już jest na dysku, nie zapisuje jej zawartości do plików tymczasowych.
- **Nigdy nie nadpisuje** (D39): `renameat2(RENAME_NOREPLACE)`; gdy system plików celu tego nie obsługuje, `link()` ze sprawdzeniem liczby dowiązań i usunięcie `.part` (ścieżka sprawdzona testem ze wstrzykniętym błędem, nie na prawdziwym NFS ani SMB); gdy nie działa też `link()`, jasny błąd przed startem, nigdy zwykły `rename`. Rozstrzyga próba na własnych plikach w katalogu docelowym.
- **Ograniczenia systemu plików celu** (D39): pliki ponad limit FAT32 dają błąd przed startem, który wymienia je z nazwy. Gdy `fsync` katalogu nie jest obsługiwany, `syncfs`. Czas modyfikacji porównywany z dokładnością systemu plików (FAT 2 s, exFAT 10 ms).
- **Alarm o plikach 0-bajtowych** na karcie (zwykle objaw uszkodzonej karty) — ostrzeżenie przed startem.
- **Kontrola kompletności na koniec**: każdy zaznaczony plik ma zweryfikowaną kopię na miejscu.
- Pliki kopiowane po kolei (czytnik SD nie zyskuje na równoległości).
- Postęp: pliki, bajty, szybkość, szacowany czas. „Anuluj” dokańcza bieżący plik.
- **Zamknięcie okna w trakcie importu**: pytanie, dokończenie bieżącego pliku, stop; reszta zostaje `pending` do wznowienia (D38).
- **Wznawianie**: stan zadania i każdego pliku w bazie; po wyjęciu karty lub zamknięciu programu — przy ponownym włożeniu tej samej karty propozycja dokończenia zadania.
- **Wyjęcie karty a błąd pliku** (D43): po błędzie odczytu karty silnik od razu sprawdza urządzenie odczytem z pominięciem pamięci podręcznej. Karty nie ma: plik wraca do `pending`, import jest przerwany bez błędu. Karta odpowiada: to błąd tego pliku; trzy takie pod rząd przerywają import, ale liczą się tylko pliki, które zawodzą pierwszy raz. Błędy odczytu wznowienie ponawia. Odłączony albo zablokowany iPhone (błąd FUSE, katalogu telefonu nie ma albo nie daje czytać) to to samo co wyjęta karta (D102).
- **Porównanie planu z kartą przed wznowieniem** (D40): każdy plik planu musi mieć na karcie tę samą ścieżkę, rozmiar i czas; przesunięcie czasu o pełne kwadranse do ±14 h jest zgodne, bo FAT zapisuje czas lokalny. Pliki `copied` są czytane z karty jeszcze raz i porównane z zapisaną sumą. Przy tej samej etykiecie i UUID, ale innej zawartości: okno „Zawartość karty się zmieniła” z przyciskami „Dokończ N niezmienionych”, „Porzuć resztę” i „Nie teraz”. Istniejąca kopia starej treści zostaje na dysku.
- **Porzucenie bez karty** (D111): przerwany import, którego karty nie ma, można porzucić w szczegółach w Dzienniku, po pytaniu; znikają tylko jego pliki `.part`.

### 4.6. Szablon metadanych (sidecar)
- Opcjonalny szablon: autor, prawa autorskie, słowa kluczowe, miejsce/opis; w Preferencjach, a w panelu importu tylko przełącznik z przyciskiem do nich (D66).
- Zapis **wyłącznie do pliku .xmp obok zdjęcia**, ta sama konwencja nazwy co tryb sidecar w Kadrze. JPEG i MP4 nietknięte.
- Pole na nazwę sesji jako zmienną w opisie (np. `{session}`).

### 4.7. Dziennik importów i duplikaty
- Tabela importów: data, źródło (etykieta i UUID woluminu), liczba plików, wynik.
- Tabela plików: ścieżka na karcie, ścieżka docelowa, rozmiar, SHA-1, data zdjęcia z aparatu, przesunięcie zegara w sekundach (D79), stan (`pending` / `copied` / `verified` / `uploaded` / `deleted_from_card` / `error`), komunikat błędu.
- Tabela zdjęć na dysku: ścieżka, rozmiar, czas modyfikacji, rodzaj, klucz ujęcia, SHA-1 (gdy znana z importu).
- **Szybkie rozpoznanie już zaimportowanych przy skanie karty** bez czytania całych plików, po kluczu ujęcia w tabeli zdjęć na dysku (D46): zdjęcie — rodzaj, rozmiar, EXIF `DateTimeOriginal` z ułamkiem sekundy, model aparatu; film — rodzaj, rozmiar, czas `mvhd` w UTC. Plik z datą tylko z czasu modyfikacji nie ma klucza i jest rozpoznawany po rozmiarze i SHA-1 zawartości, liczonej tylko wtedy, gdy na dysku jest już plik o tym samym rozmiarze ze znaną sumą, czyli skopiowany przez Harvest (D105). Klucz to ocena bez porównania treści; pewność daje suma przy kopiowaniu (D33).
- Duplikat rozpoznawany po kluczu albo po treści, nie po nazwie (licznik plików w Lumixie się zeruje).
- **Przeglądanie zdjęć na dysku** w tle przy każdym starcie (D49), żeby rozpoznawać zdjęcia zgrane wcześniej innymi programami: katalog Obrazy i każdy katalog docelowy z dziennika; tylko nagłówki plików, z `O_NOATIME`, bez zapisu w przeglądanych katalogach; potem tylko pliki nowe i zmienione; pauza w trakcie importu i w trybie oszczędzania energii.
- Widok Dziennik (D50): lista importów bez limitu, szczegóły w układzie podsumowania z błędami, ostrzeżeniami, pominiętymi i porzuconymi, stan przeglądania zdjęć na dysku. „Dokończ” dokańcza dokładnie ten przerwany import, „Ponów N plików” ponawia pliki, których nie udało się skopiować, z wynikiem w tym samym imporcie; oba po porównaniu z kartą jak przy wznowieniu, tylko gdy źródło jest dostępne i nie trwa inny import. „Otwórz w Plikach” otwiera katalog docelowy (D51).

### 4.8. Usuwanie z karty — bramka
Przycisk **„Usuń N plików z karty”** jest aktywny tylko, gdy jednocześnie (D56), dla całego importu:
1. import jest zakończony, bez plików czekających,
2. bez błędów, także bez plików 0 B i porzuconych,
3. bez ostrzeżeń,
4. każdy plik ma sumę z odczytu karty w tym imporcie, zgodną z sumą kopii z dysku; duplikat w miejscu docelowym liczy się tylko wtedy, gdy obie sumy policzono w tym imporcie z faktycznego odczytu, nigdy z samej bazy (D37),
5. zawartość karty nie różniła się od planu (D40),
6. karta tego importu jest w czytniku i można na niej pisać,
7. każda kopia jest na miejscu,
8. jeśli w Preferencjach włączono „usuwaj dopiero po wysłaniu do Immicha” — każdy plik jest wysłany i nie jest w koszu serwera (D54).

Katalog jako źródło nie ma bramki, iPhone też nie: z telefonu nic nie jest usuwane, a w miejscu bramki jest zdanie o tym (D96). Otwarta bramka pokazuje jeden wiersz „Kopie sprawdzone” i gdzie są kopie; zamknięta tylko niespełnione warunki, każdy z powodem, i nieaktywny przycisk.

Rozpoznanie „już zaimportowane” przy skanie (4.7) jest oceną po kluczu, bez porównania treści: takie pliki nigdy nie liczą się do bramki. Liczy się wyłącznie zgodność sum z odczytu w tym imporcie (D37, D47).

Okno potwierdzenia z liczbą plików i rozmiarem. Usuwane są tylko pliki zaimportowane w tym zadaniu, nigdy cała karta i nigdy formatowanie. Pod przyciskiem zdanie, że kartę najlepiej formatować w aparacie.
Przed usunięciem każdego pliku kopia jest czytana z dysku jeszcze raz i porównywana z sumą z importu; niezgodna zatrzymuje całe usuwanie i zamyka bramkę na stałe (D57). Usuwanie nigdy nie jest automatyczne (D58). Gdy włączono „usuwaj dopiero po wysłaniu do Immicha”, przed pierwszym plikiem serwer jest pytany po SHA-1 o wszystkie pliki importu: gdy któregoś nie ma, jest w koszu albo serwer nie odpowiada, nic nie jest usuwane (D87). Bramka jest w podsumowaniu i w szczegółach importu w Dzienniku.
Błąd wysyłki do Immicha nie zamyka bramki, gdy ustawienie „usuwaj dopiero po wysłaniu do Immicha” jest wyłączone: bramka dotyczy kopii i weryfikacji (D28).

### 4.9. Immich
- Preferencje: adres serwera, klucz API (w keyringu), opcjonalny album docelowy, „wysyłaj automatycznie po imporcie”.
- Przed wysyłką: sprawdzenie, które pliki serwer już ma (po SHA-1) — tych nie wysyła; pliku z kosza serwera nie wysyła ani nie przywraca (D54).
- Wysyłka z danymi pliku (nazwa, czas utworzenia i modyfikacji, oba z czasu modyfikacji kopii) oraz sidecarem .xmp, jeśli powstał.
- Kolejka w bazie, wznawialna: przerwana wysyłka dokańcza się przy następnym uruchomieniu; czeka w trakcie importu, przy oszczędzaniu energii i w sieci mierzonej (D52).
- Zmiana adresu serwera albo klucza w trakcie wysyłki: przebieg kończy pliki w drodze (najwyżej dwa, D88) i staje, a następny rusza z nowymi ustawieniami; po zmianie adresu na inny pliki, które czekały na dotychczasowy, czekają na nowy. Import, którego pliki czekają na koniec trwającego przebiegu, mówi „Czeka w kolejce” (D78).
- Klucz tylko w bazie kluczy; adres `http://` tylko w sieci lokalnej i przez Tailscale (D76); certyfikaty tylko z magazynu systemu, bez omijania błędów (D53). Na odblokowanie bazy kluczy program czeka najwyżej 60 s (D112).
- Postęp w oknie, błędy w dzienniku.
- Wysyłane są wyłącznie pliki w stanie `verified`. Ustawienie „wysyłaj automatycznie po imporcie” oznacza: po weryfikacji kopii (D28).
- Wysyłka idzie z kopii w katalogu docelowym, nie z karty; kartę można wyjąć po zakończeniu importu. Sidecar .xmp brany jest z tego samego katalogu.
- Gdy serwer jest niedostępny przy imporcie: import kończy się normalnie, pliki zostają w kolejce w stanie `verified`, podsumowanie importu podaje, ile plików czeka na wysyłkę. Wysyłka rusza przy następnym uruchomieniu programu, po „Wyślij teraz” albo sama, gdy serwer znów odpowiada (co 5 min, D89). Błąd trafia do dziennika.
- Przy włączonym „usuwaj dopiero po wysłaniu do Immicha” pliki niewysłane nie przechodzą bramki usuwania i zostają na karcie.
- Niewysłane pliki są w podsumowaniu informacją („N plików czeka na wysyłkę”), nie ostrzeżeniem importu.
- Immich od wersji 3.0: punkty końcowe sprawdzania i wysyłki są od niej bez zmian, a pól `deviceAssetId` i `deviceId` nie ma (D52).
- „Wyślij teraz” w grupie „Immich” podsumowania i szczegółów w Dzienniku, także dla starszych importów (D55); bierze także pliki z kosza serwera i wysłane pod innym adresem (D90); pliki katalogu, którego nie ma, czekają i ruszają same, gdy jego dysk wróci (D91).
- Z pliku `.xmp` wysłanego ze zdjęciem Immich bierze opis i słowa kluczowe (tagi). Do plików, które serwer już ma, nic nie jest dosyłane (D108).
- „Łącz pary RAW+JPG w stosy” w Preferencjach, domyślnie wyłączone: po wysłaniu obu plików pary stos z JPG na wierzchu, tylko z plików, które Harvest sam wysłał jako nowe; brak uprawnienia `stack.create` nie wstrzymuje wysyłki (D109).

### 4.10. Po imporcie
- „Wysuń” iPhone'a odmontowuje oba jego wpisy afc (pliki i dokumenty aplikacji), aparat zostaje dla GNOME; we Flatpaku, który nie może odmontować, tylko zdejmuje telefon z listy (D99, D101).
- Przycisk **„Wysuń kartę”**, opcja „wysuń automatycznie po imporcie”, która nie działa, gdy bramka jest otwarta i nic jeszcze nie usunięto; wtedy kartę wysuwa „Gotowe” (D58).
- Powiadomienie systemowe z podsumowaniem (ile plików, ile pominiętych, ewentualne problemy).
- Przycisk „Otwórz w Plikach” dla katalogu z importem.

### 4.11. Zmiana nazw plików na dysku
Osobny tryb aplikacji („Zmień nazwy”) dla plików, które już są na dysku — niezależnie od tego, czy przyszły przez importer.

**Wybór plików**
- Katalog (z opcją „z podkatalogami”), zaznaczone pliki przeciągnięte z Plików albo otwarte przez „Otwórz za pomocą”.
- Filtr typów: zdjęcia, filmy, wszystko.

**Wzorzec**
- Ten sam silnik i te same tokeny co w imporcie (4.4), więc wzorzec raz ustawiony działa w obu miejscach. Domyślnie zmienia się tylko nazwa pliku; opcja „Uporządkuj też katalogi” pozwala użyć pełnej ścieżki (np. przenieść luźne zdjęcia do układu `{YYYY}/{date}/`).
- Gotowe presety (wbudowane, nie do usunięcia); wzorce zapisane w Preferencjach są tylko w imporcie:
  - **Data i godzina** — `{YYYY}-{MM}-{DD}_{HH}{mm}{ss}{ext|lower}`
  - **Data, sesja, licznik** — `{date}_{session}_{counter}{ext|lower}`
  - **Do pokazu slajdów (Kdenlive)** — `{YYYY}-{MM}-{DD}_{HH}{mm}{ss}_{counter}{ext|lower}` z licznikiem „od 1 w katalogu”, 4 cyfry, rozszerzenia małymi literami. Cel: nazwy sortujące się bajt po bajcie zgodnie z czasem wykonania, bo producent `qimage`/`pixbuf` w MLT układa sekwencję obrazów przez `strcmp` po nazwach plików (nie naturalnie, z rozróżnianiem wielkości liter), a Kdenlive filtruje po jednym rozszerzeniu. Preset działa dla mieszanki aparatów (Lumix `P102xxxx.JPG` + iPhone `IMG_xxxx.jpg`), bo porządek bierze z daty EXIF, nie z nazwy aparatu; licznik rozstrzyga serie z tej samej sekundy. W opisie presetu w UI ostrzeżenie: zegary obu aparatów muszą być zgodne albo poprawione w Preferencjach; HEIC z iPhone'a trzeba wcześniej wyeksportować do JPEG (Kdenlive go nie wczyta).
  - **Oryginalna nazwa z aparatu** — przywraca nazwę zapisaną w dzienniku importu (tylko dla plików, które przeszły przez importer).
- Zdjęcia i filmy aparatu z poprawionym zegarem mają czas poprawiony (4.4, D79), według ustawienia z tej chwili, nie z importu; uwaga w tabeli mówi, które to pliki. Film bez modelu w pliku zostaje bez zmian (D81).
- Dodatkowe tokeny: `{num}` — sama część liczbowa oryginalnej nazwy (np. `1234` z `P1001234.JPG`), `{w}` — dzień tygodnia, `{subsec}` — ułamek sekundy, `{folder}` — nazwa katalogu nadrzędnego, `{exif:Klucz}` — dowolne pole EXIF.
- Modyfikatory tokenów: wielkie/małe litery, wycinek znaków, wartość domyślna gdy pole puste, np. `{camera|lower}`, `{name|1:4}`, `{session|default:bez-nazwy}`.
- Licznik w trzech trybach: ciągły (jak w imporcie), od 1 w każdym katalogu, od 1 w każdym dniu; ustawialny start, krok i liczba cyfr.
- Znajdź i zamień (zwykły tekst lub wyrażenie regularne) jako ostatni etap.
- Rozszerzenia małymi literami (`.JPG` → `.jpg`) daje `{ext|lower}` we wzorcu, tak jak w gotowych presetach; osobnej opcji nie ma.

**Data wykonania**
- Kolejność źródeł: EXIF `DateTimeOriginal` → data z kontenera MP4/MOV → czas modyfikacji pliku.
- Pliki, dla których użyto czasu modyfikacji, są wyraźnie oznaczone w podglądzie.
- Dwa zdjęcia z tą samą nową nazwą (seria z jednej sekundy) rozróżniane przyrostkiem `-1`, `-2`, według czasu wykonania (D61). Ułamek sekundy trafia do nazwy tylko z `{subsec}` we wzorcu.

**Podgląd i bezpieczeństwo**
- Tryb zapamiętuje ostatnio użyte ustawienia: preset, „Z podkatalogami”, „Usuń puste katalogi” (D60).
- Tabela „stara nazwa → nowa nazwa” aktualizowana na żywo przy zmianie wzorca; konflikty i pliki bez daty podświetlone, przycisk „Zmień nazwy” nieaktywny, dopóki jest konflikt.
- Nigdy nie nadpisuje istniejącego pliku.
- Zmiana dwufazowa (najpierw nazwy tymczasowe, potem docelowe), żeby zamiany typu A→B i B→A działały poprawnie.
- **Pliki towarzyszące zmieniają nazwę razem ze zdjęciem** albo wcale (D60): sidecary `.xmp` (obie konwencje: `IMG.xmp` i `IMG.JPG.xmp`) oraz pliki o tej samej nazwie i innym rozszerzeniu (np. RW2 obok JPG, 4.2).
- **Cofnij**: każda operacja zapisana w bazie (stara i nowa ścieżka każdego pliku); „Cofnij ostatnią zmianę nazw” dostępne także po ponownym uruchomieniu programu. Dziennik zmian nazw widoczny obok dziennika importów. Po cofnięciu w części szczegóły pokazują pliki, które zostały z nowymi nazwami, i mówią dlaczego (D86).
- Przerwana operacja (awaria, zamknięcie) jest przy następnym uruchomieniu cofana (D62) — nigdy nie zostaje pół na pół.
- W trakcie zmiany nazw i jej cofania nie zaczyna się żaden import, wysyłka ani usuwanie z karty, a w trakcie usuwania z karty żadna zmiana nazw ani jej cofanie (D110).
- Zmiany nazw nie można cofnąć, gdy trwa import do tego samego katalogu.

**Zgodność z resztą systemu**
- Kadr: śledzi katalogi monitorem plików, więc zmianę nazwy wyłapie sam (to samo co przeniesienie w Nautilusie).
- Immich: zmiana nazwy nie zmienia sumy pliku, więc nie powstaje duplikat; zdjęcie wysłane wcześniej zachowuje w Immichu starą nazwę.
- Dziennik importu (4.7) aktualizuje ścieżki docelowe po zmianie nazwy, żeby rozpoznawanie duplikatów dalej działało.

## 5. Interfejs (szkic)

- **Okno główne** (D82): panel boczny od góry do dołu z własnym nagłówkiem i ikoną „Wybierz katalog…”, w nim karty, katalogi i miejsce docelowe; obok pasek z przełącznikiem widoków i menu ☰, miniatury w sesjach i dolny pasek: wolne miejsce, rozmiar zaznaczenia, „Zaznaczenie” z menu „Zaznacz wszystko”, „Zaznacz tylko nowe” i „Odznacz wszystko”, przycisk „Importuj”. W oknie do 600 sp pasek pokazuje w jednej linii tylko liczbę plików i rozmiar, bez wolnego miejsca (D41).
- **Panel importu** (rozwijany lub boczny): katalog docelowy, wzorzec z podglądem ścieżki, nazwa sesji, „Dodaj metadane z szablonu” (D66), przełączniki „wyślij do Immicha” i „wysuń po imporcie”, szacowany czas bez podawania prędkości (D41).
- **Ekran postępu** (D45): bez ramki, kolumna wyśrodkowana: podgląd ostatnio zweryfikowanego zdjęcia, „N z M”, źródło, pasek, rozmiar z pozostałym czasem (prędkość w podpowiedzi), błędy jedną linią, gdy są, i „Anuluj”.
- **Ekran podsumowania** (D45): w tym samym stylu kilka miniatur z importu, wynik, jedną linią liczby, których nie mówi nagłówek ani listy, listy problemów, „Usuń z karty” (z bramką), „Wysuń kartę”, „Otwórz w Plikach”.
- **Preferencje** (D64): Ogólne (katalog docelowy, próg sesji, zegar aparatu, „Importuj RAW”, powiadomienia), Nazwy (wzorce, licznik), Metadane (szablon .xmp), Immich, Karta (wysuwanie, usuwanie dopiero po wysłaniu, automatyczny import).
- **Zmień nazwy**: ustawienia w panelu bocznym okna (D82), gdy katalog jest otwarty: wybór plików lub katalogu, „Gotowy wzorzec”, pole wzorca z listą tokenów, opcje licznika i „znajdź i zamień”, tabela „stara → nowa nazwa”, przycisk „Zmień nazwy” i „Cofnij”.
- **Dziennik** (D50): lista importów (od M6 także zmian nazw), szczegóły importu, stan przeglądania zdjęć na dysku w trakcie.

Makiety (11 ekranów, jasny i ciemny motyw) leżą w `docs/makiety/` (pliki `.html` i `.png`; mapowanie elementów na widżety libadwaita i odstępstwa w `docs/makiety/README.md`). Przed każdym krokiem interfejsu makiety są czytane i oglądane.

### 5.1. Spójność wizualna i nowe widżety libadwaita

Zasady obowiązujące przy każdym ekranie, sprawdzane w teście każdego kamienia milowego:

1. **Tylko widżety libadwaita i GTK4, zero własnego CSS** poza kolorem akcentu systemu. Żadnych ręcznie rysowanych kontrolek, własnych cieni, gradientów ani własnych czcionek — wygląd ma być nieodróżnialny od aplikacji GNOME Core (Pliki, Loupe, Ustawienia).
2. **Jeden akcent** — systemowy `accent-color` z AdwStyleManager (użytkownik wybiera w Ustawieniach GNOME). Kolory stanów tylko przez klasy `.success`, `.warning`, `.error`, `.accent` — nigdy hex w kodzie.
3. **Odstępy z HIG**: 6/12/18/24 px, karty i listy w `.boxed-list`, grupy w `AdwPreferencesGroup` z tytułami, marginesy stron 12–18 px; zawartość główna w `AdwClamp` tam, gdzie jest tekst.
4. **Ikony wyłącznie symboliczne z motywu Adwaita** (`*-symbolic`), bez emoji i bez własnych kolorowych ikon w UI; w GNOME 51 ikony SVG renderuje GtkSvg, więc symboliczne przebarwiają się poprawnie we wszystkich stanach.
5. **Ruch**: tylko animacje wbudowane w libadwaita (przejścia AdwNavigationView, AdwDialog, toasty). Libadwaita sama respektuje `prefers-reduced-motion`; nie dodawać własnych animacji.
6. **Adaptacyjność** przez `AdwBreakpoint`: boczny panel chowany pod przyciskiem poniżej 1000 px, przełącznik widoków na dół poniżej 600 px, panel importu staje się `AdwBottomSheet`, nagłówki się zwijają. Minimum 360 px szerokości.
7. **Tekst**: zdania bez kropki w etykietach, pełne zdania w opisach; polski przez gettext w konwencji zespołu GNOME.

Widżety z najnowszych wydań, które mają być użyte (zamiast składania z GtkBox/GtkListBox):

| Element programu | Widżet | Od wersji |
|---|---|---|
| Boczny panel źródeł (karty, katalogi, miejsce docelowe) z sekcjami, licznikami w sufiksie i upuszczaniem katalogu z Plików na listę | `AdwSidebar` w `AdwOverlaySplitView` (chowany przy wąskim oknie), `prefix`/`suffix` | 1.9 / 1.10 |
| Przełącznik Import · Zmień nazwy · Dziennik na środku paska nagłówka, na dole do 600 px (D80) | `AdwViewSwitcher` i `AdwViewSwitcherBar` + `AdwViewStack` | 1.0 |
| Pasek nagłówka i dolny pasek z przyciskiem „Importuj” | `AdwToolbarView` (styl `raised` dla dolnego paska) | 1.4 |
| Panel importu i tryb „Zmień nazwy” (ustawienia obok treści) | `AdwOverlaySplitView`; przy wąskim oknie `AdwBottomSheet` | 1.4 / 1.6 |
| Presety wzorca w panelu importu, tryby licznika, filtr typów | `AdwToggleGroup` | 1.7 |
| Podpowiedzi nazw sesji („Ostatnie: …”) | `AdwWrapBox` z przyciskami `.pill` | 1.7 |
| Preferencje, z listą zapisanych wzorców | `AdwPreferencesDialog`, `AdwPreferencesGroup` | 1.5 |
| Skanowanie karty | `AdwSpinnerPaintable` na `AdwStatusPage` w miejscu ujęć, nie modalne | 1.6 |
| Potwierdzenie usunięcia z karty | `AdwAlertDialog` z przyciskiem `destructive` | 1.5 |
| „Cofnij” po zmianie nazw | `AdwToast` z akcją | 1.0 |
| Uwagi w tabeli zmiany nazw (ostrzeżenie/błąd) | klasy `.warning` i `.error` nadawane w kodzie | 1.0 |
| Skróty klawiszowe | `AdwShortcutsDialog` ładowany automatycznie z `shortcuts-dialog.ui` | 1.8 |
| Przycisk w liście („Dodaj bieżący wzorzec”, „Sprawdź połączenie”) | `AdwButtonRow` | 1.6 |
| Okno „O programie” | `AdwAboutDialog` | 1.5 |
| Ujęcia w sesjach | `GtkListView` z nagłówkami sesji (`header-factory`); wiersz to rząd kafelków przeliczany przy zmianie szerokości; recykling widżetów (1000 zdjęć bez zacięć); kafelek: `.card` → `GtkOverlay` → `GtkPicture` + nakładki, pole wyboru `.selection-mode` w rogu (D17, D20) | GTK 4.12 |

Nie używać: `GtkStackSidebar` (zastąpione przez `AdwViewSwitcherSidebar`), `GtkShortcutsWindow` (przestarzałe od 1.8), `AdwEnumListModel` (przestarzałe od 1.10, jest `GtkEnumList`), osobnych plików `style-dark.css` (zamiast tego media queries, ale i tak nie mamy własnego CSS).

**Zasada wyglądu: ładnie, ale bez przytłaczania.** Czysta libadwaita bez własnego stylowania. Na ekranie głównym tylko: źródła, miniatury w sesjach, nazwa sesji i jeden przycisk „Importuj”; pasek nagłówka bez dodatkowych przycisków. Panel importu pokazuje tylko to, co zmienia się przy konkretnym imporcie (katalog, wzorzec, nazwy sesji, Immich, wysunięcie); reszta (szablon .xmp, osobny wzorzec dla filmów, lista tokenów, licznik, znajdź i zamień) w Preferencjach lub pod „Więcej opcji”. Domyślne wartości tak dobrane, żeby zwykły import nie wymagał dotykania niczego poza nazwą sesji. Ostrzeżenia tylko wtedy, gdy naprawdę coś jest nie tak.

## 6. Kamienie milowe

Każdy kamień milowy dzielony na kroki; po każdym kroku test i zgoda przed następnym.

**Stan prac** (zastępowany w commicie kończącym krok; najwyżej 150 słów):
- **Zrobione:** M1–M7 (D16–D113). Harvest 0.1.0 i 0.1.1 opublikowane 7, 0.2.0 10, 0.2.1 11, 0.3.0 i 0.4.0 13, 0.5.0 17, 0.6.0 18, 0.7.0 20, 0.7.1 21, 0.8.0 22, 0.8.1 i 0.9.0 24, 0.9.1 27, 0.9.2 29, 0.9.3 30, 0.9.4 31 grudnia 2026: tagi, wydania na GitHubie, repozytorium flatpak.bojanowski.me.
- **W 0.9.4:** prośba o tryb pamięci USB dla aparatu w PTP. **W 0.9.5** (przygotowane): poprawki z audytu, głównie „Zmień nazwy”, Dziennik i dokończenie importu.
- **Następne:** „Później” w sekcji 2.
- **Gałęzie:** tylko `main`.
- **Niesprawdzone na sprzęcie:** szybkość importu z karty UHS-II; `link()` na NFS i SMB; digiKam na prawdziwej karcie; zmiana nazw w katalogu, który obserwuje Kadr; sekwencja w Kdenlive; kolory HEIC w Display P3 we Flatpaku; baner karty sprzed startu z nowymi zdjęciami; zmiana adresu w trakcie wysyłki; karta z „&”; usuwanie z karty po odzyskaniu dostępu.

### M1 — okno i podgląd karty
1. Szkielet aplikacji (Adwaita, ID `me.bojanowski.Harvest`, ikona tymczasowa, gettext).
2. Wykrywanie nośnika z `DCIM/` przez GIO, lista źródeł, „Wybierz katalog…”.
3. Skan karty: lista plików, daty z EXIF / MP4.
4. Siatka miniatur z podglądów osadzonych i pierwszej klatki filmu.
5. Grupowanie w sesje po przerwach, zaznaczanie, pasek wolnego miejsca.

**Test:** włożenie karty z Lumixa otwiera okno, miniatury i grupy pokazują się w kilka sekund, interfejs płynny. Przegląd wyglądu wg 5.1: AdwSidebar z sekcjami, AdwViewSwitcher, zero własnego CSS, zwężenie okna do 360 px nie psuje układu.

### M2 — silnik kopiowania
1. Wzorzec ścieżki z tokenami, podgląd na żywo, presety, licznik ciągły. Silnik wzorców od początku jako osobny moduł, niezależny od importu (użyje go M6).
2. Baza: tabele importów i plików (4.7), czyli dziennik importów i stan kolejki, oraz licznik ciągły (D34, D35).
3. Kopiowanie z weryfikacją (4.5 pkt 1–4), zachowanie czasu modyfikacji.
4. Kontrola miejsca, alarm 0-bajtowy, kontrola kompletności, kolizje nazw. Nieistniejący katalog docelowy powstaje przy imporcie; odczyt jego wolnego miejsca nie daje ostrzeżenia GLib.
5. Postęp, anulowanie, wznawianie po wyjęciu karty.
6. Nazwa sesji z podpowiedziami, szablon metadanych do .xmp.

**Test:** import karty; `sha1sum` kopii zgodny z kartą; czasy modyfikacji zachowane; wyjęcie karty w połowie i wznowienie kończą import poprawnie. Przegląd wyglądu wg 5.1.

### M3 — dziennik i duplikaty
Na tabelach z M2 (D34):
1. Schemat 6: tabela zdjęć na dysku z kluczem ujęcia, migracja plików zweryfikowanych w M2.
2. Import dopisuje swoje pliki do tej tabeli przy weryfikacji.
3. Rozpoznanie przy skanie i zaznaczenie domyślne, „Zaznacz tylko nowe” (D46, D48).
4. Wygląd już zaimportowanych w siatce i nagłówku sesji, odróżniony od przygaszenia odznaczonych ujęć (D20).
5. Przeglądanie zdjęć na dysku w tle (D49); w teście obciążeniowym wariant ze zmianami plików w trakcie przeglądania.
6. Widok Dziennik według makiety 07 (D50).
7. „Dokończ”, „Ponów” i „Otwórz w Plikach” z Dziennika (D51).

**Test:** ponowne włożenie tej samej karty — wszystko oznaczone jako już zaimportowane i odznaczone; zdjęcia zgrane wcześniej digiKamem też rozpoznane; bramka usuwania liczy tylko pliki z sumami z tego importu (D47). Przegląd wyglądu wg 5.1.

### Preferencje
Przed M4, bo M4 potrzebuje okna na stronę „Immich” (D64):
1. Okno i strona „Ogólne”: katalog docelowy, próg sesji.
2. Strona „Nazwy”: wzorzec zdjęć i osobny wzorzec filmów, własne wzorce, licznik (D67).
3. Strona „Metadane”; szablon znika z panelu importu, zostaje przełącznik z przyciskiem do strony (D66).
4. „Importuj RAW” (D65): plan importu, pasek, rozpoznanie i zaznaczenie po obu stronach przełącznika.

**Test:** zmiana każdego ustawienia widoczna od razu w panelu importu i w liście ujęć, bez ponownego uruchomienia; wartości domyślne nie zmieniają zachowania. Przegląd wyglądu wg 5.1.

### M4 — Immich
1. Strona „Immich” w Preferencjach: adres, klucz w bazie kluczy, „Sprawdź połączenie” (D53).
2. Klient HTTP i fałszywy serwer do testów, bez okna.
3. Kolejka w bazie i wątek wysyłki: pytanie o duplikaty, ponowienia, pauzy, kosz (D52, D54).
4. Panel importu („Wyślij do Immicha”) i podsumowanie z „Wyślij teraz” (D55).
5. Dziennik: pliki czekające i niewysłane, linia stanu.
6. Album z tokenami i plik .xmp w wysyłce.

**Test:** import + wysyłka; ponowna wysyłka niczego nie dubluje; w Immichu ani jednego duplikatu względem wcześniejszych wysyłek przez immich-cli. Przegląd wyglądu wg 5.1.

### M5 — karta po imporcie i automatyzacja
1. Osiem warunków i karta bramki, z nieaktywnym przyciskiem (D56).
2. Silnik usuwania z testami na obrazach kart, z ponownym odczytem kopii (D57).
3. Przycisk, okno potwierdzenia, postęp, Dziennik.
4. „Wysuń kartę”, opcja automatycznego wysuwania (D58); strona „Karta” w Preferencjach.
5. Powiadomienia, wpis `x-content/image-dcf` w `.desktop` i uruchamianie z argumentem, automatyczny import po włożeniu karty (D59).

**Test:** bramka blokuje usuwanie przy jakimkolwiek błędzie; usunięte są tylko pliki z tego importu; Lumix czyta kartę bez problemu. Przegląd wyglądu wg 5.1.

### M6 — zmiana nazw plików na dysku
1. Wspólny silnik wzorców: dodatkowe tokeny, modyfikatory, tryby licznika, znajdź i zamień (D60).
2. Plan zmian jako czysta funkcja, z kompletami plików i konfliktami (D60, D61).
3. Zmiana dwufazowa, zapis w bazie, cofanie, cofnięcie przerwanej operacji przy starcie (D62).
4. Ekran „Zmień nazwy”: wybór plików i katalogu, „Gotowy wzorzec”, tabela podglądu, zapamiętane ustawienia.
5. Dziennik zmian nazw, ścieżki w dzienniku importu i w tabeli zdjęć na dysku (D63).
6. Opcja „Uporządkuj też katalogi”, otwieranie plików z Plików.

**Test:** zmiana nazw katalogu z kilkuset zdjęciami na `{YYYY}-{MM}-{DD}_{HH}{mm}{ss}` — nazwy zgodne z datą wykonania, sidecary .xmp przemianowane razem, Kadr pokazuje zdjęcia pod nowymi nazwami, „Cofnij” przywraca wszystko; sumy plików przed i po identyczne. Przegląd wyglądu wg 5.1.

### M7 — wydanie
1. Flatpak (sam manifest zaraz po M4, przed M5, bez wydawania): dostęp do `/run/media` (odczyt i zapis — usuwanie z karty), `xdg-pictures`, sieć (Immich), Secret Service; exiv2 i gexiv2 jako moduły manifestu (jak w Loupe), bo `org.gnome.Platform` ich nie ma; exiv2 budowany z obsługą BMFF (daty z HEIC).
2. Dystrybucja przez wspólne repozytorium Flatpak flatpak.bojanowski.me (razem z openExpress, Vumi i Baseboard; D19).
3. Metainfo: `url` (strona, zgłoszenia, repozytorium, wsparcie), `translation`, `provides`/`binary`, `screenshots`, `branding`, `releases`; zrzuty ekranu, README.
4. Polskie tłumaczenie.
5. Pierwsze wydanie.

Niesprawdzone, do sprawdzenia przed wydaniem: miniatury HEIC we Flatpaku (GdkPixbuf z glycin) i ich kolory przy zdjęciach Display P3 (iPhone).

## 7. Zasady repozytorium

- Kod, commity, README, metainfo, teksty UI — po angielsku; `docs/` po polsku.
- Commity podpisane, bez dopisków w stopce wiadomości.

## 8. Jakość — wymagania wspólne dla wszystkich kroków

- Jedno polecenie sprawdza wszystko: `build-aux/check.sh` — formatowanie, clippy w buildzie debug i release z `-D warnings`, `meson test`. Z `--quick` (formatowanie, clippy debug, testy) przed każdym commitem.
- Linty jako błąd (`[lints]` w `Cargo.toml`): `unsafe_code`, `unused_qualifications`, a z clippy `undocumented_unsafe_blocks`, `too_many_lines` (próg 150 linii w `clippy.toml`), `allow_attributes_without_reason`, `match_same_arms`, `option_option`, `ref_option`, `needless_pass_by_value`, `unnecessary_wraps`, `unused_self`, `redundant_else`. Świadomy wyjątek to `#[expect(…, reason = "…")]` przy kodzie. `unsafe` tylko w modułach FFI, każdy blok z komentarzem `// SAFETY:`.
- Bez nieużywanych zależności (`unused_crate_dependencies`) i bez martwego kodu, także nieużywanych metod (`unused-methods`); kod tylko dla buildu debug sprawdza clippy w buildzie release.
- Zmiana układu usuwa w tym samym commicie stary kod, testy, teksty, zasoby i wiersze makiet; wiadomość commita wymienia je w części „Removed:”.
- Nowa opcja, klucz ustawień, parametr albo abstrakcja dopiero przy drugim użyciu. Test `options`: każdy klucz schematu jest czytany, każda cecha Cargo i każda akcja są używane.
- Każdy nowy test raz nie przechodzi na zepsutym kodzie; wiadomość commita mówi jak („Fails without the change:”).
- Przejście przez aplikację (`tour`, tylko build debug, na niewidocznym ekranie) klika każdy klikalny element; klikalny element bez oczekiwania albo brak oczekiwanego elementu to błąd testu. Ostrzeżenie albo błąd GTK lub GLib w testach to błąd.
- Przed zamknięciem kamienia milowego przechodzi test obciążeniowy usuwania źródła w trakcie robienia miniatur.
- Czytanie źródła nie zmienia na nim ani bajtu; sprawdza to test na obrazie karty.
- Żaden test nie pomija się po cichu: `meson test` ustawia `HARVEST_TESTS_STRICT=1`, wtedy brak narzędzia albo biblioteki to błąd.
- Tłumaczenia kompletne, bez wpisów fuzzy i przestarzałych (`translations`); każdy tekst z kodu trafia do szablonu tłumaczeń (`gettext-extract`); w polskim po słowie jednoliterowym jest spacja nierozdzielająca (`pl-spaces`).
- Zasoby bez sierot, bez własnego arkusza stylów, tylko klasy GTK i libadwaita, bez kolorów w kodzie (`resources`).
- Zgodność z makietami: element jak w `docs/makiety/README.md` albo odstępstwo zapisane tam w kolumnie „Odstępstwo”; zrzuty `build-aux/zrzuty.sh` przy 1200 i 360 px, w jasnym i ciemnym motywie.
- Kod wzięty z Kadru ma w drugiej linii źródło i commit Kadru: „unchanged” albo „adapted” z powodem; `build-aux/kadr-drift.py` porównuje go z Kadrem.
- Komentarze i dokumenty opisują, jak jest dziś; przebieg prac jest w historii gita (`history`), daty tylko w `docs/DECYZJE.md`. „Stan prac” to krótka lista zastępowana w commicie kończącym krok (`work-status`).
- `LICENSE` i linia SPDX w każdym pliku źródłowym (`spdx`): GPL-3.0-or-later, metainfo CC0-1.0, ikony CC-BY-SA-4.0.
- Commity małe, podpisane, temat po angielsku do 72 znaków; zmiana planu w osobnym commicie.
- CI na GitHubie (`.github/workflows/ci.yml`): przy każdym pushu i PR na `main`, w uprzywilejowanym kontenerze Fedory 45 (przestrzenie nazw i FUSE dla `tour` i testu portalu) na runnerze `ubuntu-24.04`, z akcjami przypiętymi do commitów: `cargo fmt --check`, clippy debug i release, `meson test` z `tour` bez pominiętych testów i shellcheck; testy na obrazach kart i `tour` w piaskownicy Flatpaka zostają na komputerze autora.

## 9. Decyzje

Decyzje z datami są w `docs/DECYZJE.md`; odwołania „Dxx” w tym dokumencie prowadzą tam.

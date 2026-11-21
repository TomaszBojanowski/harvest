# Decyzje

Decyzje projektu Harvest, z datą. Jak aplikacja działa dziś i co jest w planie, opisuje
`PLAN.md`; przebieg prac jest w historii gita. Decyzja zastąpiona w całości albo w części ma
w kolumnie „Decyzja” dopisek **zastąpione przez Dxx** z zakresem. Nowa decyzja dostaje kolejny
numer i datę. Paragrafy (§) w kolumnie „Skutek” to rozdziały `PLAN.md`.

| # | Data | Decyzja | Skutek |
|---|---|---|---|
| D1 | 2026-10-28 | Osobna aplikacja, niezależna od Kadru; Kadr widzi nowe zdjęcia w `~/Obrazy`. | §4.11 |
| D2 | 2026-10-28 | Plik nigdy nie jest modyfikowany (bajt w bajt). | §1 |
| D3 | 2026-10-28 | Konfigurowalny wzorzec ścieżki z tokenami. | §4.4 |
| D4 | 2026-10-28 | Pomijanie duplikatów po treści, weryfikacja kopii, wysyłka do Immicha. | §4.5, §4.7, §4.9 |
| D5 | 2026-10-28 | Opcja usuwania z karty, tylko za bramką bezpieczeństwa; nigdy formatowanie. | §4.8 |
| D6 | 2026-10-28 | Z przeglądu innych programów: niezależna weryfikacja, alarm 0-bajtowy, kontrola kompletności, bramka usuwania, wznawianie, kontrola miejsca (narzędzia filmowe); sesje po przerwach w czasie i nazwy sesji z podpowiedziami (Rapid Photo Downloader); wyszarzanie już zaimportowanych (Lightroom); automatyczny import po włożeniu karty (Photo Mechanic); licznik ciągły (Capture One); druga kopia — później. | §4 |
| D7 | 2026-10-28 | Szablon metadanych zapisywany tylko do .xmp obok zdjęcia. | §4.6 |
| D8 | 2026-10-28 | Bez autoobrotu, konwersji DNG, raportów MHL i synchronizacji RAW+JPEG. | §2 |
| D9 | 2026-10-28 | Filmy MP4/MOV importowane tym samym wzorcem, data z kontenera z przeliczeniem z UTC. | §4.4 |
| D10 | 2026-10-28 | Wersja 1 tylko czytnik kart i katalogi; USB/PTP później. | §2 |
| D11 | 2026-10-28 | Nazwa **Harvest** (`me.bojanowski.Harvest`) z drugiej rundy propozycji: zbiory — po dniu w terenie plony z karty trafiają do spichlerza. Odrzucona nazwa „Offload” (trzy istniejące programy o tej nazwie w tej samej niszy). Sprawdzona: brak kolizji na Flathubie i wśród importerów zdjęć. Ikona: motyw zbiorów (np. snop albo kłos w ramce zdjęcia), paleta GNOME — **zastąpione przez D18** w części o ikonie. | nagłówek `PLAN.md` |
| D12 | 2026-10-28 | Rozbudowany moduł zmiany nazw także dla plików już na dysku (np. według daty wykonania), na wspólnym silniku wzorców z importem; podgląd, pliki towarzyszące, cofanie. Osobny kamień milowy M6, wydanie przesunięte na M7. | §4.11, §6 |
| D13 | 2026-10-28 | Wbudowany preset „Do pokazu slajdów (Kdenlive)”: `{YYYY}-{MM}-{DD}_{HH}{mm}{ss}_{counter}{ext|lower}`, licznik od 1 w katalogu — żeby sekwencja obrazów w MLT (sortowanie `strcmp`) szła w kolejności wykonania także przy zdjęciach z kilku aparatów. | §4.11 |
| D14 | 2026-10-28 | RAW (RW2) w wersji 1 jako pełnoprawne zdjęcia: data z EXIF przez gexiv2, miniatura z osadzonego podglądu JPEG (gdy brak — ikona zastępcza). Para JPG+RW2 o tej samej nazwie bazowej to jedno ujęcie: jeden kafelek „RAW+JPG”, import i zmiana nazw razem. Po pierwszej karcie z RW2 (53 z 653 plików). | §2, §4.2 |
| D15 | 2026-10-28 | „Ustawienia” w menu ☰, nie przypięte na dole panelu bocznego jak na makiecie 01: tam umieszczają je aplikacje GNOME, a panel boczny w wąskim oknie jest schowany. Uzasadnienie z 2026-11-21; pierwsze (przyrostek `AdwSidebar` dopiero w libadwaita 1.10) odpadło z D16. | `docs/makiety/README.md` (01) |
| D16 | 2026-11-21 | Minimum GNOME 51 (GTK 4.24, libadwaita 1.10), bez osobnej ścieżki dla GNOME 50 i bez cechy Cargo `gnome_51`. Zastępuje zapis o GNOME 50 jako minimum i o fladze dla GNOME 51. | §3, §5.1 |
| D17 | 2026-11-21 | Ujęcia w sesjach jako `GtkListView` z nagłówkami sesji; wiersz to rząd kafelków przeliczany przy zmianie szerokości okna. `GtkGridView` odrzucony: nie ma nagłówków sekcji. | §4.2, §5.1, `docs/makiety/README.md` (01) |
| D18 | 2026-11-21 | Ikona: karta SD z etykietą w postaci zdjęcia złotego pola ze słońcem (rodzina z ikoną Kadru); zestaw: kolorowa 128 px, wariant Devel w paski, symboliczna 16 px; licencja CC-BY-SA-4.0. Zastępuje D11 w części o ikonie. | `data/icons/` |
| D19 | 2026-11-21 | Dystrybucja przez wspólne repozytorium Flatpak flatpak.bojanowski.me (razem z openExpress, Vumi i Baseboard). | §6 (M7) |
| D20 | 2026-11-21 | Zaznaczenie ujęcia pokazuje pole wyboru (`.selection-mode`) w prawym dolnym rogu kafelka `.card`; plakietka zostaje w prawym górnym, godzina w lewym dolnym, więc przy 360 px pole niczego nie zasłania. Odznaczone ujęcie ma przygaszoną miniaturę (`opacity` 0,5); godzina, plakietka i pole zostają w pełni widoczne. Wariant z ramką (kafelek jako `GtkToggleButton` z `.card:checked`, sam albo razem z polem wyboru) odrzucony: ramka jest ledwo widoczna, zwłaszcza w ciemnym motywie. | §4.2, `docs/makiety/README.md` (01) |
| D21 | 2026-11-21 | Próg przerwy między sesjami (90 min) jako stała w kodzie; ustawienie (klucz GSettings) dochodzi razem z oknem Preferencji. | §4.2 |
| D22 | 2026-11-21 | Domyślnie wszystkie ujęcia źródła zaznaczone. | §4.2 |
| D23 | 2026-11-21 | Kliknięcie kafelka przełącza jego zaznaczenie (model pól wyboru), nie zaznacza samego klikniętego. | §4.2 |
| D24 | 2026-11-21 | Pole „Sesja” w nagłówku sesji w M2 (krok 5), nie w M1. | §6 (M2) |
| D25 | 2026-11-21 | Przycisk „Importuj N plików” w dolnym pasku dopiero w M2; w M1 pasek pokazuje zaznaczenie i wolne miejsce. | §6 (M1, M2) |
| D26 | 2026-11-21 | Rok w nagłówku sesji tylko wtedy, gdy jest inny niż bieżący. | §4.2 |
| D27 | 2026-11-21 | Czas z daty pliku bez korekty przesunięcia strefy czasowej; plik bez daty w metadanych może trafić do innej sesji i jest oznaczony „~”. Korekta dopiero przy rzeczywistej karcie z takimi plikami: na karcie z Lumixa wszystkie 653 pliki mają datę z EXIF albo z `mvhd`. | §4.4 |
| D28 | 2026-11-21 | Do Immicha idą wyłącznie pliki w stanie `verified`, z kopii w katalogu docelowym (sidecar .xmp z tego samego katalogu), nie z karty; „wysyłaj automatycznie po imporcie” znaczy: po weryfikacji kopii. Serwer niedostępny przy imporcie nie zatrzymuje importu: pliki czekają w kolejce, podsumowanie podaje ich liczbę, wysyłka rusza przy następnym uruchomieniu albo po „Wyślij teraz”, błąd trafia do dziennika. Przy „usuwaj dopiero po wysłaniu do Immicha” pliki niewysłane zostają na karcie; gdy to ustawienie jest wyłączone, błąd wysyłki nie zamyka bramki usuwania, która dotyczy kopii i weryfikacji. Niewysłane pliki są w podsumowaniu informacją („N plików czeka na wysyłkę”), nie ostrzeżeniem importu. | §4.9, §4.8 |
| D29 | 2026-11-21 | Nagłówek sesji i podtytuł okna liczą ujęcia, nie pliki: „2 zdjęcia (1 z RAW), 1 film”. Pliki liczy tylko pasek zaznaczenia. | §4.2, `docs/makiety/README.md` (01) |
| D30 | 2026-11-21 | Zaznaczanie myszą bez znajomości skrótów. Cały kafelek jest celem kliknięcia; klik przełącza ujęcie. Przeciągnięcie od kafelka nadaje wszystkim ujęciom od pierwszego do tego pod kursorem, w kolejności ujęć przez rzędy i sesje, stan, jaki dostało pierwsze (odwrotny do jego stanu sprzed naciśnięcia); ujęcia poza zakresem wracają do stanu sprzed przeciągania, Esc anuluje całość, kursor nad przerwą, nagłówkiem albo pustym miejscem zostawia zakres przy ostatnim kafelku. Przy krawędzi listy albo poza nią lista przewija się sama, płynnie, z prędkością rosnącą przy krawędzi, w rytmie klatek; kółko myszy działa w trakcie. Zakres liczony na danych, odświeżane tylko związane kafelki; licznik w pasku na żywo, w pasku „Zaznacz wszystko” i „Odznacz wszystko”. Bez prostokąta zaznaczenia. Palec przewija listę, stuknięcie przełącza ujęcie; zakres palcem po długim naciśnięciu nie wszedł: wymaga przejęcia gestu od przewijania listy, a nie ma tu ekranu dotykowego, na którym dałoby się to sprawdzić. | §4.2, §5 |

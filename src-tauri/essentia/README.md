# Essentia music extractor (Windows)

`streaming_extractor_music.exe` — официальная сборка Essentia для Windows из
AcousticBrainz. Через неё Python-движок считает BPM и тональность.

- Версия: Essentia `v2.1_beta2-1-ge3940c0` (music extractor 1.0), 32-бит.
- Архив: <https://data.metabrainz.org/pub/musicbrainz/acousticbrainz/extractors/essentia-extractor-v2.1_beta2-1-ge3940c0-win-i686.zip>
- SHA-1 архива: `271230742cb92ee16347478c763ed2454a1d4e01`
- SHA-256 exe: `1d8e52b9730ca744a288552919be75637a01b154fc3b591fd4259a15779de680`
- Лицензия: AGPL-3.0, <https://github.com/MTG/essentia>

В репозитории лежит только сжатый `streaming_extractor_music.exe.xz`
(~3,6 МБ из ~20 МБ): так обновление приложения скачивает заметно меньше.
`scripts/fetch_essentia.py` заново скачивает и проверяет официальный архив,
затем пересобирает `.xz`.

Exe встроен в `music-tools.exe` (`include_bytes!`) и распаковывается в
`%LOCALAPPDATA%\MusicTools\bin` при первом анализе. Так автообновление одного
exe продолжает работать: отдельный файл в `resources` не нужен.

Почему не Python-пакет: у Essentia нет колёс для Windows (только Linux и
macOS), а сборка из исходников требует MSVC и десятков C++-зависимостей.
Официальный Windows-экстрактор запускается как отдельный процесс из
Python-движка и даёт те же алгоритмы `RhythmExtractor2013` и `KeyExtractor`.

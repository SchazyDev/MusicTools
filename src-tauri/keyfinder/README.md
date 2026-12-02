# libKeyFinder (Windows)

`keyfinder.exe` — статическая сборка обёртки над
[libKeyFinder](https://github.com/mixxxdj/libkeyfinder), библиотекой
определения тональности, которую использует Mixxx. Через неё Python-движок
считает тональность трека.

- Сборка: [spydr97/libkeyfinder-windows](https://github.com/spydr97/libkeyfinder-windows) v1.0.0
- Ссылка: <https://github.com/spydr97/libkeyfinder-windows/releases/download/v1.0.0/libkeyfinder.exe>
- SHA-256: `348796feecdaa92434d71b80ca82d3f847edb1e464cee1b205e68e56300aa49d`
- Лицензия: GPL-3.0-or-later (обёртка и libKeyFinder), ссылок на DLL нет

Запуск: `keyfinder.exe <raw_float32_mono> <sample_rate>`, на stdout —
`D minor`. Движок сам декодирует файл в тот же моно-16-битный WAV, что нужен
Essentia, и передаёт библиотеке поток float32.

Почему libKeyFinder: FL Studio не раскрывает алгоритм определения тональности, а
его серверные парсеры (например, Essentia) путают мажор с параллельным минором.
libKeyFinder — открытая реализация, на которой работают Mixxx, DJ-Tools и
плагин KeyDetector для DAW.

Exe встроен в `music-tools.exe` (`include_bytes!`) и распаковывается в
`%LOCALAPPDATA%\MusicTools\bin` при первом анализе: отдельный файл в
`resources` для автообновления одного exe не нужен.

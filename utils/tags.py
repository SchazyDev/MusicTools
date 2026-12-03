"""Теги аудиофайлов: чтение и запись через mutagen.

Формат определяется по самому файлу: mp3 (ID3), flac и ogg (Vorbis comment),
m4a (MP4). WAV получает запись тегов вместе с сохранением формата, а aac
(raw ADTS) теги не поддерживает — такой файл остаётся только для чтения.

Поле, которого нет в файле, читается как пустая строка, номер — как `None`.
Запись меняет только переданные поля и сохраняет всё остальное в файле:
пустое поле означает «не трогать», строка из пробелов — «удалить тег».
"""

from mutagen.id3 import ID3, TALB, TCON, TDRC, TIT2, TPE1, TPE2, TRCK
from mutagen.mp4 import MP4Tags

EMPTY = {"title": "", "artist": "", "album": "", "album_artist": "",
         "date": "", "genre": "", "track": None}

#: Поле интерфейса -> ключ Vorbis comment (flac, ogg) и MP4-атома.
VORBIS = {
    "title": "title", "artist": "artist", "album": "album",
    "album_artist": "albumartist", "date": "date", "genre": "genre",
    "track": "tracknumber",
}
MP4 = {
    "title": "\xa9nam", "artist": "\xa9ART", "album": "\xa9alb",
    "album_artist": "aART", "date": "\xa9day", "genre": "\xa9gen",
    "track": "trkn",
}


def _text(tag, key):
    value = tag.get(key) if tag else None
    if isinstance(value, list):
        value = value[0] if value else None
    if isinstance(value, tuple):  # trkn в MP4
        value = value[0] if value else None
    return "" if value is None else str(value)


def _track(tag, key):
    value = tag.get(key) if tag else None
    if isinstance(value, list):
        value = value[0] if value else None
    if isinstance(value, tuple):
        value = value[0] if value else None
    try:
        number = int(value)
    except (TypeError, ValueError):
        return None
    return number if number > 0 else None


def read_tags(path):
    """Читает теги; пустая строка — тега нет."""
    import mutagen

    result = dict(EMPTY)
    audio = mutagen.File(path)
    if audio is None:
        raise RuntimeError("формат файла не поддерживается")
    tag = audio.tags
    if tag is None:
        return result

    if isinstance(tag, ID3):  # mp3
        for field, name in (("title", "TIT2"), ("artist", "TPE1"),
                            ("album", "TALB"), ("album_artist", "TPE2"),
                            ("date", "TDRC"), ("genre", "TCON")):
            frame = tag.get(name)
            result[field] = "" if frame is None else str(frame.text[0])
        frame = tag.get("TRCK")
        if frame is not None:
            try:
                result["track"] = int(str(frame.text[0]).split("/")[0])
            except ValueError:
                pass
    elif isinstance(tag, MP4Tags):  # m4a
        for field, key in MP4.items():
            result[field] = _track(tag, key) if field == "track" else _text(tag, key)
    else:  # Vorbis comment: flac, ogg
        for field, key in VORBIS.items():
            if field == "track":
                value = _track(tag, key)
                result[field] = value if value is not None else _track(tag, "track")
            else:
                result[field] = _text(tag, key)
    return result


def _set_vorbis(tag, fields):
    for field, key in VORBIS.items():
        if field not in fields:
            continue
        if key in tag:
            del tag[key]
        value = fields[field]
        if field == "track":
            if "track" in tag:
                del tag["track"]
            if value is not None:
                tag["tracknumber"] = str(value)
        elif value is not None:
            tag[key] = value


def write_tags(path, fields):
    """Меняет переданные поля; `None` в значении удаляет тег."""
    import mutagen

    audio = mutagen.File(path)
    if audio is None:
        raise RuntimeError("формат файла не поддерживается")
    if path.lower().endswith(".wav"):
        raise RuntimeError("wav не поддерживает теги: сохраните в mp3, flac или m4a")
    if not fields:
        return

    kind = audio.__class__.__module__.split(".")[1]
    if isinstance(audio.tags, ID3):
        tag = audio.tags
        if tag is None:
            audio.add_tags()
            tag = audio.tags
        for field, frame in (("title", TIT2), ("artist", TPE1), ("album", TALB),
                             ("album_artist", TPE2), ("date", TDRC), ("genre", TCON)):
            if field not in fields:
                continue
            tag.delall(frame.__name__)
            value = fields[field]
            if value is not None:
                tag.add(frame(encoding=3, text=str(value)))
        if "track" in fields:
            tag.delall("TRCK")
            value = fields["track"]
            if value is not None:
                tag.add(TRCK(encoding=3, text=str(value)))
    elif kind == "mp4":
        if audio.tags is None:
            audio.add_tags()
        tag = audio.tags
        for field, key in MP4.items():
            if field not in fields:
                continue
            if key in tag:
                del tag[key]
            value = fields[field]
            if value is None:
                continue
            if field == "track":
                tag["trkn"] = [(value, 0)]
            else:
                tag[key] = [str(value)]
    else:
        tag = audio.tags
        if tag is None:
            raise RuntimeError("у файла нет тегов для записи")
        _set_vorbis(tag, fields)

    audio.save()


def normalize(raw):
    """Поля формы → изменения для записи.

    Пустое или отсутствующее поле тег не трогает: так альбом можно записать
    в очередь файлов, не стирая остальные теги. Строка из пробелов удаляет
    тег — единственный способ стереть значение.
    """
    fields = {}
    for field in EMPTY:
        if field not in raw:
            continue
        value = raw.get(field)
        if value is None:
            continue
        text = str(value)
        if text == "":
            continue
        if not text.strip():
            fields[field] = None
            continue
        text = text.strip()
        if field == "track":
            if not text.isdigit() or not 1 <= int(text) <= 9999:
                raise ValueError("Номер трека должен быть числом от 1 до 9999.")
            fields[field] = int(text)
        else:
            fields[field] = text
    return fields

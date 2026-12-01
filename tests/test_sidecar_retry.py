"""Повтор запроса yt-dlp другими клиентами YouTube.

По умолчанию YouTube отвечает «Sign in to confirm you're not a bot»; клиенты
`tv_embedded`/`android` отдают ссылки без входа, поэтому движок повторяет
запрос. Проверяется сам выбор попыток, без сети.
"""

import pytest

from utils import sidecar


class FakeDownloadError(Exception):
    pass


class FakeYdl:
    attempts = []
    fail_with = None
    result = {"title": "тест", "formats": []}

    def __init__(self, options):
        self.options = options
        clients = options.get("extractor_args", {}).get("youtube", {}).get("player_client")
        FakeYdl.attempts.append(clients)

    def __enter__(self):
        return self

    def __exit__(self, *exc_info):
        return False

    def extract_info(self, url, download):
        if self.attempts[-1] is None and FakeYdl.fail_with is not None:
            raise FakeYdl.fail_with
        if self.attempts[-1] is None:
            raise FakeDownloadError("Sign in to confirm you're not a bot")
        return FakeYdl.result

    def prepare_filename(self, info):
        return "C:/temp/file.mp4"


class FakeYtDlp:
    YoutubeDL = FakeYdl
    utils = type("Utils", (), {"DownloadError": FakeDownloadError})


@pytest.fixture(autouse=True)
def fake_ytdlp(monkeypatch):
    FakeYdl.attempts = []
    FakeYdl.fail_with = None
    monkeypatch.setattr(sidecar, "yt_dlp", FakeYtDlp)


def test_bot_check_retries_with_youtube_clients():
    info, expected = sidecar.extract_with_retry(
        "https://www.youtube.com/shorts/abc", {"format": "best"}, download=True
    )

    assert info["title"] == "тест"
    assert expected == "C:/temp/file.mp4"
    assert FakeYdl.attempts == [None, ["tv_embedded", "android"]]


def test_other_errors_are_not_retried():
    FakeYdl.fail_with = FakeDownloadError("Video unavailable")

    with pytest.raises(FakeDownloadError, match="Video unavailable"):
        sidecar.extract_with_retry("https://www.youtube.com/watch?v=abc", {}, download=False)

    assert FakeYdl.attempts == [None]


def test_non_youtube_urls_have_no_retry():
    FakeYdl.fail_with = FakeDownloadError("Sign in to confirm you're not a bot")

    with pytest.raises(FakeDownloadError):
        sidecar.extract_with_retry("https://vkvideo.ru/video-1_2", {}, download=False)

    assert FakeYdl.attempts == [None]


def test_last_attempt_reports_russian_hint(monkeypatch):
    def always_bot(self, url, download):
        raise FakeDownloadError("Sign in to confirm you're not a bot")

    monkeypatch.setattr(FakeYdl, "extract_info", always_bot)

    with pytest.raises(RuntimeError, match="YouTube требует вход"):
        sidecar.extract_with_retry("https://youtu.be/abc", {}, download=False)

<script lang="ts">
  /**
   * Вкладка «Стемы»: разделение треков на 4 или 6 стемов моделью Demucs.
   *
   * Модель Demucs работает в Python-движке; здесь очередь файлов, выбор
   * нужных стемов, общий прогресс по очереди и отмена. Результат сначала
   * пишется во временную папку, а место сохранения выбирается после
   * разделения — как в «Конвертации».
   */
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import {
    commands,
    describeError,
    onJobEvent,
    type JobEvent,
    type ToolDescriptor,
  } from "../lib/ipc";

  let { descriptor }: { descriptor: ToolDescriptor } = $props();

  const ALLOWED = ["mp3", "wav", "flac", "aac", "ogg", "m4a"];

  /** Все стемы каждой модели: порядок и подписи для интерфейса. */
  const STEMS_4: { id: string; label: string }[] = [
    { id: "vocals", label: "Вокал" },
    { id: "drums", label: "Ударные" },
    { id: "bass", label: "Бас" },
    { id: "other", label: "Инструменты" },
  ];
  const STEMS_6: { id: string; label: string }[] = [
    { id: "vocals", label: "Вокал" },
    { id: "drums", label: "Ударные" },
    { id: "bass", label: "Бас" },
    { id: "guitar", label: "Гитара" },
    { id: "piano", label: "Пиано" },
    { id: "other", label: "Инструменты" },
  ];

  let files = $state<string[]>([]);
  let sixStems = $state(false);
  let selected = $state<string[]>(STEMS_4.map((stem) => stem.id));

  let jobId = $state<number | null>(null);
  /** Временная папка готового задания: ждёт выбора места сохранения. */
  let pendingDir = $state<string | null>(null);
  /** События, пришедшие до возврата `job_id` из IPC. */
  let pending: JobEvent[] = [];
  let percent = $state(0);
  let status = $state("");
  let errorText = $state("");
  let successText = $state("");

  let unlistenJobs: (() => void) | null = null;
  let unlistenDrop: (() => void) | null = null;

  const busy = $derived(jobId !== null);
  const stems = $derived(sixStems ? STEMS_6 : STEMS_4);
  const canStart = $derived(files.length > 0 && selected.length > 0 && !busy);

  function fileName(path: string): string {
    const parts = path.split(/[\\/]/);
    return parts[parts.length - 1] || path;
  }

  function hasAllowedExtension(path: string): boolean {
    const dot = path.lastIndexOf(".");
    if (dot < 0) return false;
    return ALLOWED.includes(path.slice(dot + 1).toLowerCase());
  }

  function toggleStem(id: string): void {
    selected = selected.includes(id)
      ? selected.filter((item) => item !== id)
      : [...selected, id];
  }

  function setSixStems(value: boolean): void {
    sixStems = value;
    selected = (value ? STEMS_6 : STEMS_4).map((stem) => stem.id);
  }

  function addPaths(paths: string[]): void {
    errorText = "";
    successText = "";
    const rejected: string[] = [];
    const next = [...files];
    for (const path of paths) {
      if (!hasAllowedExtension(path)) {
        rejected.push(fileName(path));
        continue;
      }
      if (!next.includes(path)) next.push(path);
    }
    files = next;
    if (rejected.length > 0) {
      errorText = `Файлы не добавлены (неподдерживаемый формат): ${rejected.join(", ")}`;
    }
  }

  async function addFiles(): Promise<void> {
    try {
      const selectedFiles = await open({
        title: "Выберите аудиофайлы",
        multiple: true,
        filters: [{ name: "Аудиофайлы", extensions: ALLOWED }],
      });
      if (!selectedFiles) return;
      addPaths(Array.isArray(selectedFiles) ? selectedFiles : [selectedFiles]);
    } catch (error) {
      errorText = describeError(error);
    }
  }

  function removeFile(path: string): void {
    files = files.filter((item) => item !== path);
  }

  function clearFiles(): void {
    files = [];
    errorText = "";
    successText = "";
    percent = 0;
    status = "";
  }

  async function start(): Promise<void> {
    if (files.length === 0) {
      errorText = "Выберите аудиофайлы.";
      return;
    }
    if (selected.length === 0) {
      errorText = "Выберите хотя бы один стем.";
      return;
    }
    errorText = "";
    successText = "";
    pendingDir = null;
    percent = 0;
    status = "Подготовка...";
    pending = [];
    try {
      const id = await commands.stemsStart({ files, stems: selected, six_stems: sixStems });
      jobId = id;
      const early = pending.filter((event) => event.job_id === id);
      pending = [];
      for (const event of early) applyEvent(event);
    } catch (error) {
      status = "";
      pending = [];
      errorText = describeError(error);
    }
  }

  /** Спрашивает папку уже после успешного разделения. */
  async function offerSave(dir: string): Promise<void> {
    try {
      const chosen = await open({
        title: "Выберите папку для стемов",
        directory: true,
        multiple: false,
      });
      const destination = chosen && !Array.isArray(chosen) ? chosen : null;
      if (!destination) {
        pendingDir = dir;
        return;
      }
      successText = `Стемы сохранены: ${await commands.saveStems(dir, destination)}`;
      pendingDir = null;
    } catch (error) {
      pendingDir = dir;
      errorText = describeError(error);
    }
  }

  async function cancel(): Promise<void> {
    const active = jobId;
    if (active === null) return;
    try {
      await commands.cancelJob(active);
    } catch (error) {
      errorText = describeError(error);
    }
  }

  /**
   * Событие задания может прийти раньше, чем IPC вернёт `job_id`: мгновенный
   * сбой движка завершает задание до ответа. Такие события копятся.
   */
  function handleEvent(event: JobEvent): void {
    if (event.kind !== "stems") return;
    if (jobId === null) {
      pending.push(event);
      return;
    }
    if (event.job_id !== jobId) return;
    applyEvent(event);
  }

  function applyEvent(event: JobEvent): void {
    if (event.job_id !== jobId) return;
    switch (event.state) {
      case "progress":
        percent = event.percent;
        break;
      case "status":
        status = event.message;
        break;
      case "ok":
        jobId = null;
        percent = 100;
        status = "Разделение завершено.";
        if (event.path) void offerSave(event.path);
        else successText = event.message;
        break;
      case "canceled":
        jobId = null;
        percent = 0;
        status = "Разделение отменено.";
        break;
      case "failed":
        jobId = null;
        percent = 0;
        status = "";
        errorText = event.message;
        break;
    }
  }

  onMount(() => {
    let disposed = false;

    void onJobEvent(handleEvent).then((unsubscribe) => {
      if (disposed) unsubscribe();
      else unlistenJobs = unsubscribe;
    });

    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "drop") addPaths(event.payload.paths);
      })
      .then((unsubscribe) => {
        if (disposed) unsubscribe();
        else unlistenDrop = unsubscribe;
      });

    return () => {
      disposed = true;
      unlistenJobs?.();
      unlistenDrop?.();
    };
  });
</script>

<section>
  <h2>{descriptor.title}</h2>
  <p class="muted">{descriptor.description}</p>

  <div class="card">
    <div class="actions">
      <button onclick={() => void addFiles()} disabled={busy}>Добавить файлы</button>
      <button onclick={clearFiles} disabled={busy || files.length === 0}>Очистить</button>
      <span class="muted">Файлов: {files.length}</span>
    </div>

    {#if files.length === 0}
      <p class="muted">
        Перетащите аудиофайлы в окно или нажмите «Добавить файлы». Поддерживаются
        mp3, wav, flac, aac, ogg, m4a. Разделение идёт моделями htdemucs (4
        стема) и htdemucs_6s (6 стемов).
      </p>
    {:else}
      <ul class="files">
        {#each files as path (path)}
          <li>
            <span class="name" title={path}>{fileName(path)}</span>
            <button
              class="remove"
              onclick={() => removeFile(path)}
              disabled={busy}
              title="Убрать из списка"
            >
              Убрать
            </button>
          </li>
        {/each}
      </ul>
    {/if}

    <fieldset class="stems" disabled={busy}>
      <legend>Модель</legend>
      <label>
        <input
          type="radio"
          name="stems-mode"
          checked={!sixStems}
          onchange={() => setSixStems(false)}
        />
        4 стема
      </label>
      <label>
        <input
          type="radio"
          name="stems-mode"
          checked={sixStems}
          onchange={() => setSixStems(true)}
        />
        6 стемов
      </label>
    </fieldset>

    <fieldset class="stems" disabled={busy}>
      <legend>Стемы в результате</legend>
      {#each stems as stem (stem.id)}
        <label>
          <input
            type="checkbox"
            checked={selected.includes(stem.id)}
            onchange={() => toggleStem(stem.id)}
          />
          {stem.label}
        </label>
      {/each}
    </fieldset>

    <p class="muted">
      Demucs считает все стемы выбранной модели, поэтому лишние можно просто не
      сохранять. Файлы называются «Имя трека_Стем»: «Judas_Vocals.wav»,
      «Judas_Instruments.wav». Место сохранения выбирается после разделения;
      готовые файлы не перезаписываются.
    </p>

    <div class="actions">
      {#if busy}
        <button class="danger" onclick={() => void cancel()}>Отмена</button>
      {:else}
        <button class="primary" disabled={!canStart} onclick={() => void start()}>
          Разделить на стемы
        </button>
      {/if}
      {#if pendingDir !== null && !busy}
        <button onclick={() => void offerSave(pendingDir as string)}>Сохранить стемы</button>
      {/if}
    </div>

    {#if busy || percent > 0}
      <div class="progress" aria-label="Ход выполнения">
        <span style:width={`${percent}%`}></span>
      </div>
    {/if}

    {#if status}
      <p class="muted">{status}</p>
    {/if}

    {#if errorText}
      <p class="error">{errorText}</p>
    {/if}

    {#if successText}
      <p class="ok">{successText}</p>
    {/if}
  </div>
</section>

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: 12px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 14px 16px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .stems {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 16px;
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 12px;
    margin: 0;
  }

  .stems legend {
    padding: 0 4px;
  }

  .stems label {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .files {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 6px;
  }

  .files li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--border);
  }

  .files li:last-child {
    border-bottom: none;
  }

  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    user-select: text;
  }

  .remove {
    padding: 2px 8px;
    font-size: 12px;
  }

  p {
    margin: 0;
  }

  .error {
    color: #ffb3b0;
    white-space: pre-line;
    user-select: text;
  }

  .ok {
    color: var(--ok);
    user-select: text;
    word-break: break-all;
  }
</style>

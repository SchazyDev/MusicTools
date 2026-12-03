<script lang="ts">
  /**
   * Вкладка «Теги»: чтение и запись метаданных аудио.
   *
   * Очередь файлов как на вкладке конвертации. Чтение показывает теги каждого
   * файла и подставляет значения первого файла в форму — дальше их можно
   * поправить и записать во все файлы очереди.
   */
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import {
    commands,
    describeError,
    onJobEvent,
    type JobEvent,
    type TagField,
    type TagFields,
    type ToolDescriptor,
  } from "../lib/ipc";

  let { descriptor }: { descriptor: ToolDescriptor } = $props();

  const ALLOWED = ["mp3", "wav", "flac", "aac", "ogg", "m4a"];

  const FIELDS: { key: TagField; label: string }[] = [
    { key: "title", label: "Название" },
    { key: "artist", label: "Исполнитель" },
    { key: "album", label: "Альбом" },
    { key: "album_artist", label: "Альбом исполнитель" },
    { key: "track", label: "Номер трека" },
    { key: "date", label: "Год" },
    { key: "genre", label: "Жанр" },
  ];

  let files = $state<string[]>([]);
  /** Файлы, по которым форма уже заполнена: не прочитанные добавляются в очередь. */
  let readPaths = $state<string[]>([]);
  let fields = $state<Record<TagField, string>>({
    title: "",
    artist: "",
    album: "",
    album_artist: "",
    track: "",
    date: "",
    genre: "",
  });

  let jobId = $state<number | null>(null);
  let jobKind = $state<"tags-read" | "tags-write" | null>(null);
  /** События, пришедшие до возврата `job_id` из IPC. */
  let pending: JobEvent[] = [];
  let percent = $state(0);
  let status = $state("");
  let errorText = $state("");
  let successText = $state("");

  let unlistenJobs: (() => void) | null = null;
  let unlistenDrop: (() => void) | null = null;

  const busy = $derived(jobId !== null);

  /** Ещё не все файлы очереди прочитаны: форма может быть заполнена не по всем. */
  const needsFill = $derived(!busy && files.some((path) => !readPaths.includes(path)));
  function fileName(path: string): string {
    const parts = path.split(/[\\/]/);
    return parts[parts.length - 1] || path;
  }

  function hasAllowedExtension(path: string): boolean {
    const dot = path.lastIndexOf(".");
    if (dot < 0) return false;
    return ALLOWED.includes(path.slice(dot + 1).toLowerCase());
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
    const added = next.length !== files.length;
    files = next;
    if (rejected.length > 0) {
      errorText = `Файлы не добавлены (неподдерживаемый формат): ${rejected.join(", ")}`;
    }
    // Форма заполняется тегами новых файлов; пока идёт чтение, остальные
    // кнопки заблокированы через `busy`.
    if (added) void start("tags-read");
  }

  async function addFiles(): Promise<void> {
    try {
      const selected = await open({
        title: "Выберите аудиофайлы",
        multiple: true,
        filters: [{ name: "Аудио", extensions: ALLOWED }],
      });
      if (!selected) return;
      addPaths(Array.isArray(selected) ? selected : [selected]);
    } catch (error) {
      errorText = describeError(error);
    }
  }

  function removeFile(path: string): void {
    files = files.filter((item) => item !== path);
    if (readPaths.includes(path)) readPaths = readPaths.filter((item) => item !== path);
    if (files.length > 0) void start("tags-read");
  }

  function clearAll(): void {
    files = [];
    readPaths = [];
    errorText = "";
    successText = "";
    percent = 0;
    status = "";
  }

  /** Данные операции `tags-shared` из `utils/sidecar.py`. */
  interface SharedFields {
    fields: Partial<Record<TagField, string | number | null>>;
    files: string[];
  }
  function isSharedPayload(data: unknown): data is SharedFields {
    return typeof data === "object" && data !== null && "fields" in data && "files" in data;
  }

  /**
   * Заполняет форму: одно поле — значение файла, много файлов — только
   * значение, общее для всех. Поле без значения в файлах остаётся пустым.
   */
  function fillFields(shared: SharedFields["fields"], paths: string[]): void {
    for (const { key } of FIELDS) {
      const value = shared[key];
      if (value === undefined || value === null || value === "") {
        fields[key] = "";
        continue;
      }
      // Номер трека у разных файлов почти всегда разный — только если он
      // один и тот же, это осмысленное общее значение.
      fields[key] = paths.length > 1 && key === "track" ? "" : String(value);
    }
  }

  async function start(kind: "tags-read" | "tags-write"): Promise<void> {
    if (files.length === 0) {
      errorText = "Выберите аудиофайлы.";
      return;
    }
    if (busy) return;
    errorText = "";
    successText = "";
    percent = 0;
    status = kind === "tags-read" ? "Чтение тегов..." : "Запись тегов...";
    jobKind = kind;
    pending = [];
    try {
      const id =
        kind === "tags-read"
          ? await commands.tagsRead({ files, fields: currentFields() })
          : await commands.tagsWrite({ files, fields: currentFields() });
      jobId = id;
      // Задание могло завершиться раньше, чем пришёл job_id: догоняем.
      const early = pending.filter((event) => event.job_id === id);
      pending = [];
      for (const event of early) applyEvent(event);
    } catch (error) {
      status = "";
      jobKind = null;
      pending = [];
      errorText = describeError(error);
    }
  }

  /** Текущие значения формы в виде, который принимает Rust. */
  function currentFields(): TagFields {
    return {
      title: fields.title,
      artist: fields.artist,
      album: fields.album,
      album_artist: fields.album_artist,
      date: fields.date,
      genre: fields.genre,
      track: fields.track,
    };
  }

  async function cancel(): Promise<void> {
    if (jobId === null) return;
    try {
      await commands.cancelJob(jobId);
    } catch (error) {
      errorText = describeError(error);
    }
  }

  /**
   * Событие задания может прийти раньше, чем IPC вернёт `job_id`: задание
   * тегов завершается за миллисекунды. Такие события копятся и применяются,
   * когда id уже известен, иначе панель навсегда остаётся на 0%.
   */
  function handleEvent(event: JobEvent): void {
    if (jobKind === null || event.kind !== jobKind) return;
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
      case "data": {
        if (jobKind === "tags-read" && isSharedPayload(event.data)) {
          // Один файл — все его поля, много — только совпадающие у всех:
          // пустые поля формы при этом не затираются.
          fillFields(event.data.fields, event.data.files);
          readPaths = event.data.files;
        }
        break;
      }
      case "ok":
        jobId = null;
        jobKind = null;
        percent = 100;
        status = "";
        successText = event.message;
        break;
      case "canceled":
        jobId = null;
        jobKind = null;
        percent = 0;
        status = "Операция отменена.";
        break;
      case "failed":
        jobId = null;
        jobKind = null;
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
      <button onclick={clearAll} disabled={busy || files.length === 0}>Очистить</button>
      <span class="muted">Файлов: {files.length}</span>
      {#if needsFill}
        <button onclick={() => void start("tags-read")} disabled={busy}>Заполнить поля по файлам</button>
      {/if}
    </div>

    {#if files.length === 0}
      <p class="muted">
        Перетащите файлы в окно или нажмите «Добавить файлы». Поддерживаются
        mp3, wav, flac, aac, ogg, m4a. Теги записываются в mp3, flac, ogg и m4a,
        wav и aac — только читаются.
        Поля формы заполняются по добавленным файлам: один файл — все его теги,
        несколько — только значения, одинаковые у всех.
      </p>
    {:else}
      <ul class="files">
        {#each files as path (path)}
          <li>
            <span class="name" title={path}>{fileName(path)}</span>
            {#if readPaths.includes(path)}
              <span class="chip">теги прочитаны</span>
            {:else}
              <span class="chip">ожидает чтения</span>
            {/if}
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

    <div class="fields">
      {#each FIELDS as field (field.key)}
        <label class="field">
          <span>{field.label}</span>
          <input
            type="text"
            inputmode={field.key === "track" ? "numeric" : undefined}
            bind:value={fields[field.key]}
            disabled={busy}
          />
        </label>
      {/each}
    </div>
    <p class="muted">
      Пустое поле оставляет тег без изменений, поэтому можно записать только
      альбом, не стирая остальное. Чтобы удалить тег, введите пробел.
      Значения применяются ко всем файлам очереди.
    </p>

    <div class="actions">
      {#if busy}
        <button class="danger" onclick={() => void cancel()}>Отмена</button>
      {:else}
        <button disabled={files.length === 0} onclick={() => void start("tags-read")}>
          Прочитать теги
        </button>
        <button class="primary" disabled={files.length === 0} onclick={() => void start("tags-write")}>
          Записать теги
        </button>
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
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    user-select: text;
  }

  .remove {
    padding: 2px 8px;
    font-size: 12px;
  }

  .chip {
    margin-left: auto;
    font-size: 12px;
    color: var(--muted);
  }

  .fields {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px 12px;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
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
  }
</style>

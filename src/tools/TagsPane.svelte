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
    type TagRow,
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
  let rows = $state<TagRow[]>([]);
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
  let percent = $state(0);
  let status = $state("");
  let errorText = $state("");
  let successText = $state("");

  let unlistenJobs: (() => void) | null = null;
  let unlistenDrop: (() => void) | null = null;

  const busy = $derived(jobId !== null);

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
    if (next.length !== files.length) {
      // Теги прочитаны по старой очереди: строки больше не соответствуют.
      rows = [];
      percent = 0;
    }
    files = next;
    if (rejected.length > 0) {
      errorText = `Файлы не добавлены (неподдерживаемый формат): ${rejected.join(", ")}`;
    }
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
    rows = rows.filter((row) => row.file !== path);
  }

  function clearAll(): void {
    files = [];
    rows = [];
    errorText = "";
    successText = "";
    percent = 0;
    status = "";
  }

  function applyRow(row: TagRow): void {
    for (const { key } of FIELDS) {
      const value = key === "track" ? row.track : row[key];
      fields[key] = value === null ? "" : String(value);
    }
  }

  async function start(kind: "tags-read" | "tags-write"): Promise<void> {
    if (files.length === 0) {
      errorText = "Выберите аудиофайлы.";
      return;
    }
    errorText = "";
    successText = "";
    percent = 0;
    status = kind === "tags-read" ? "Чтение тегов..." : "Запись тегов...";
    jobKind = kind;
    try {
      if (kind === "tags-read") {
        jobId = await commands.tagsRead({ files });
      } else {
        const payload: TagFields = {
          title: fields.title,
          artist: fields.artist,
          album: fields.album,
          album_artist: fields.album_artist,
          date: fields.date,
          genre: fields.genre,
          track: fields.track.trim() ? Number(fields.track.trim()) : null,
        };
        jobId = await commands.tagsWrite({ files, fields: payload });
      }
    } catch (error) {
      status = "";
      jobKind = null;
      errorText = describeError(error);
    }
  }

  async function cancel(): Promise<void> {
    if (jobId === null) return;
    try {
      await commands.cancelJob(jobId);
    } catch (error) {
      errorText = describeError(error);
    }
  }

  function handleEvent(event: JobEvent): void {
    if (jobId === null || event.job_id !== jobId || event.kind !== jobKind) return;
    switch (event.state) {
      case "progress":
        percent = event.percent;
        break;
      case "status":
        status = event.message;
        break;
      case "data": {
        const data = event.data as TagRow[] | null;
        if (Array.isArray(data)) {
          rows = data;
          const first = data.find((row) => row.error === null);
          if (first) applyRow(first);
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
    </div>

    {#if files.length === 0}
      <p class="muted">
        Перетащите файлы в окно или нажмите «Добавить файлы». Поддерживаются
        mp3, wav, flac, aac, ogg, m4a. Теги записываются в mp3, flac, ogg, m4a и wav.
      </p>
    {:else if rows.length === 0}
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
    {:else}
      <table>
        <thead>
          <tr>
            <th>Файл</th>
            {#each FIELDS as field (field.key)}
              <th>{field.label}</th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each rows as row (row.file)}
            <tr class:failed={row.error !== null}>
              <td class="name" title={row.file}>
                <button class="link" onclick={() => applyRow(row)} title="Подставить в форму">
                  {row.name}
                </button>
              </td>
              {#if row.error}
                <td colspan={FIELDS.length} class="error">{row.error}</td>
              {:else}
                {#each FIELDS as field (field.key)}
                  <td class="name" title={field.key === "track" ? String(row.track ?? "") : row[field.key]}>
                    {field.key === "track" ? row.track ?? "—" : row[field.key] || "—"}
                  </td>
                {/each}
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}

    <div class="fields">
      {#each FIELDS as field (field.key)}
        <label class="field">
          <span>{field.label}</span>
          <input
            type={field.key === "track" ? "number" : "text"}
            min={field.key === "track" ? "1" : undefined}
            bind:value={fields[field.key]}
            disabled={busy}
          />
        </label>
      {/each}
    </div>
    <p class="muted">
      Пустое поле удаляет соответствующий тег. Значения применяются ко всем
      файлам очереди.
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

  .link {
    padding: 0;
    border: none;
    background: none;
    color: var(--text);
    text-align: left;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .link:hover {
    text-decoration: underline;
  }

  table {
    width: 100%;
    border-collapse: collapse;
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
  }

  th,
  td {
    padding: 6px 8px;
    text-align: left;
    border-bottom: 1px solid var(--border);
    font-size: 13px;
  }

  th {
    font-weight: 600;
    color: var(--muted);
  }

  tr:last-child td {
    border-bottom: none;
  }

  tr.failed td {
    color: #ffb3b0;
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

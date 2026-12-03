<script lang="ts">
  /**
   * Вкладка «Анализ»: темп и тональность локальных файлов.
   *
   * Очередь файлов как на вкладке конвертации; результаты приходят по одному
   * событием `data` и сразу попадают в таблицу.
   */
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import {
    commands,
    describeError,
    onJobEvent,
    type AnalysisResult,
    type JobEvent,
    type ToolDescriptor,
  } from "../lib/ipc";

  let { descriptor }: { descriptor: ToolDescriptor } = $props();

  const ALLOWED = [
    "mp4", "avi", "mkv", "mov", "flv", "wmv", "webm",
    "mp3", "wav", "flac", "aac", "ogg", "m4a",
  ];

  let files = $state<string[]>([]);
  let results = $state<AnalysisResult[]>([]);

  let jobId = $state<number | null>(null);
  /** События, пришедшие до возврата `job_id` из IPC. */
  let pending: JobEvent[] = [];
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
      // Новые файлы должны быть видны: старая таблица результатов больше
      // не соответствует очереди.
      results = [];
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
        title: "Выберите файлы",
        multiple: true,
        filters: [{ name: "Медиафайлы", extensions: ALLOWED }],
      });
      if (!selected) return;
      addPaths(Array.isArray(selected) ? selected : [selected]);
    } catch (error) {
      errorText = describeError(error);
    }
  }

  function removeFile(path: string): void {
    files = files.filter((item) => item !== path);
  }

  function clearAll(): void {
    files = [];
    results = [];
    errorText = "";
    successText = "";
    percent = 0;
    status = "";
  }

  async function start(): Promise<void> {
    if (files.length === 0) {
      errorText = "Выберите файлы для анализа.";
      return;
    }
    errorText = "";
    successText = "";
    results = [];
    percent = 0;
    status = "Подготовка...";
    pending = [];
    try {
      const id = await commands.analysisStart({ files });
      jobId = id;
      // Задание могло завершиться раньше, чем пришёл job_id: догоняем.
      const early = pending.filter((event) => event.job_id === id);
      pending = [];
      for (const event of early) applyEvent(event);
    } catch (error) {
      status = "";
      pending = [];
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

  /**
   * Событие задания может прийти раньше, чем IPC вернёт `job_id`: мгновенный
   * сбой движка завершает задание до ответа. Такие события копятся.
   */
  function handleEvent(event: JobEvent): void {
    if (event.kind !== "analysis") return;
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
        const result = event.data as AnalysisResult | null;
        if (result && typeof result.file === "string") {
          results = [...results.filter((row) => row.file !== result.file), result];
        }
        break;
      }
      case "ok":
        jobId = null;
        percent = 100;
        status = "";
        successText = event.message;
        break;
      case "canceled":
        jobId = null;
        percent = 0;
        status = "Анализ отменён.";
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
      <button onclick={clearAll} disabled={busy || (files.length === 0 && results.length === 0)}>
        Очистить
      </button>
      <span class="muted">Файлов: {files.length}</span>
    </div>

    {#if files.length === 0}
      <p class="muted">
        Перетащите файлы в окно или нажмите «Добавить файлы». Поддерживаются
        mp4, avi, mkv, mov, flv, wmv, webm, mp3, wav, flac, aac, ogg, m4a.
      </p>
    {:else if results.length === 0}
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
            <th>BPM</th>
            <th>Тональность</th>
          </tr>
        </thead>
        <tbody>
          {#each results as row (row.file)}
            <tr class:failed={row.error !== null}>
              <td class="name" title={row.file}>{row.name}</td>
              {#if row.error}
                <td colspan="2" class="error">{row.error}</td>
              {:else}
                <td>
                  {#if row.bpm === null}
                    —
                  {:else}
                    {row.bpm}
                    {#if row.bpmAlt !== null}
                      <span class="muted" title="Второй кандидат: ритм можно считать вдвое быстрее или медленнее">
                        · также {row.bpmAlt}
                      </span>
                    {/if}
                  {/if}
                </td>
                <td>{row.key ?? "—"}</td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}

    <div class="actions">
      {#if busy}
        <button class="danger" onclick={() => void cancel()}>Отмена</button>
      {:else}
        <button class="primary" disabled={files.length === 0} onclick={() => void start()}>
          Анализировать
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
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    user-select: text;
  }

  .remove {
    padding: 2px 8px;
    font-size: 12px;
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
    padding: 6px 10px;
    text-align: left;
    border-bottom: 1px solid var(--border);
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

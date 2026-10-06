/**
 * Texto de la etiqueta de una fila `pending` del bloque de transcripciones
 * pendientes. Pura para poder testearla sin montar React.
 *
 * El motivo de espera (`deferred`) solo se muestra en la fila cuya carpeta
 * recibió el último aviso del planner.
 */
export type DeferredKind = 'memory' | 'cpu' | 'mode_off' | string;

export interface PendingLabelRow {
  status: string;
  attempts: number;
  folder_path: string;
}

export interface PendingDeferred {
  folderPath: string;
  kind: DeferredKind;
}

const DEFERRED_TEXT: Record<string, string> = {
  memory: 'se transcribirá cuando haya memoria',
  cpu: 'se transcribirá cuando la PC esté libre',
  mode_off: 'transcripción pausada por tu administrador',
};

export function pendingLabel(row: PendingLabelRow, deferred: PendingDeferred | null): string {
  let label = 'Pendiente de transcribir';
  if (row.attempts > 0) label += ` · reintento ${row.attempts}`;
  if (deferred && deferred.folderPath === row.folder_path) {
    const text = DEFERRED_TEXT[deferred.kind];
    if (text) label += ` · ${text}`;
  }
  return label;
}

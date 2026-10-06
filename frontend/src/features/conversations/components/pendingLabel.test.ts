import { describe, it, expect } from 'vitest';
import { pendingLabel } from './pendingLabel';

const row = { status: 'pending', attempts: 0, folder_path: 'C:/rec/a' };

describe('pendingLabel', () => {
  it('sin deferred ni intentos: texto base', () => {
    expect(pendingLabel(row, null)).toBe('Pendiente de transcribir');
  });

  it('con intentos agrega el reintento', () => {
    expect(pendingLabel({ ...row, attempts: 2 }, null)).toBe('Pendiente de transcribir · reintento 2');
  });

  it('deferred de la misma carpeta explica el motivo', () => {
    expect(pendingLabel(row, { folderPath: 'C:/rec/a', kind: 'memory' })).toBe(
      'Pendiente de transcribir · se transcribirá cuando haya memoria'
    );
    expect(pendingLabel(row, { folderPath: 'C:/rec/a', kind: 'cpu' })).toContain('cuando la PC esté libre');
    expect(pendingLabel(row, { folderPath: 'C:/rec/a', kind: 'mode_off' })).toContain(
      'pausada por tu administrador'
    );
  });

  it('deferred de otra carpeta o de tipo desconocido no cambia el texto', () => {
    expect(pendingLabel(row, { folderPath: 'C:/rec/b', kind: 'memory' })).toBe('Pendiente de transcribir');
    expect(pendingLabel(row, { folderPath: 'C:/rec/a', kind: 'otro' })).toBe('Pendiente de transcribir');
  });
});

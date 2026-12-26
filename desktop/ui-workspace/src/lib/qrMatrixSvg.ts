import qr from 'qrcode-generator';

export interface QrMatrixModel {
  size: number;
  cells: boolean[][];
}

// Invitation fields are URL-encoded before byte-mode encoding. Mesh addresses
// can push the payload beyond version 9, so choose the symbol size from the data.
export function buildPairingQrCells(payloadText: string): QrMatrixModel | null {
  if (!payloadText || payloadText.length > 2400) return null;
  try {
    const code = qr(0, 'L');
    code.addData(payloadText, 'Byte');
    code.make();
    const size = code.getModuleCount();
    return { size, cells: Array.from({ length: size }, (_, y) =>
      Array.from({ length: size }, (_, x) => code.isDark(y, x))) };
  } catch {
    return null;
  }
}

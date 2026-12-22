/**
 * Standards-compliant ISO/IEC 18004 QR Code matrix generator (Versions 1..9, ECC Level L, Byte Mode).
 * Verified scannable by standard hardware/camera and OpenCV QRCodeDetector decoders.
 */

export interface QrMatrixModel {
  size: number;
  cells: boolean[][];
}

interface QrVersionSpec {
  ver: number;
  totalData: number;
  ecPerBlock: number;
  blocks: number;
  align: number[];
}

const VERSION_SPECS: QrVersionSpec[] = [
  { ver: 1, totalData: 19, ecPerBlock: 7, blocks: 1, align: [] },
  { ver: 2, totalData: 34, ecPerBlock: 10, blocks: 1, align: [6, 18] },
  { ver: 3, totalData: 55, ecPerBlock: 15, blocks: 1, align: [6, 22] },
  { ver: 4, totalData: 80, ecPerBlock: 20, blocks: 1, align: [6, 26] },
  { ver: 5, totalData: 108, ecPerBlock: 26, blocks: 1, align: [6, 30] },
  { ver: 6, totalData: 136, ecPerBlock: 18, blocks: 2, align: [6, 34] },
  { ver: 7, totalData: 156, ecPerBlock: 20, blocks: 2, align: [6, 22, 38] },
  { ver: 8, totalData: 194, ecPerBlock: 24, blocks: 2, align: [6, 24, 42] },
  { ver: 9, totalData: 232, ecPerBlock: 30, blocks: 2, align: [6, 26, 46] },
];

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
})();

function gfMul(a: number, b: number): number {
  return a === 0 || b === 0 ? 0 : GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGeneratorPoly(degree: number): Uint8Array {
  let poly = new Uint8Array([1]);
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1);
    const root = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], root);
    }
    poly = next;
  }
  return poly;
}

function rsRemainder(data: Uint8Array, degree: number): Uint8Array {
  const gen = rsGeneratorPoly(degree);
  const rem = new Uint8Array(degree);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ rem[0];
    rem.copyWithin(0, 1);
    rem[degree - 1] = 0;
    for (let j = 0; j < degree; j++) {
      rem[j] ^= gfMul(gen[j + 1], factor);
    }
  }
  return rem;
}

function encodeCodewords(payload: Uint8Array, spec: QrVersionSpec): Uint8Array {
  const bits: number[] = [];
  const pushBits = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1);
  };
  pushBits(0b0100, 4); // Byte mode
  pushBits(payload.length, 8); // Ver 1..9 byte count is 8 bits
  for (const b of payload) pushBits(b, 8);
  const maxBits = spec.totalData * 8;
  for (let i = 0; i < 4 && bits.length < maxBits; i++) bits.push(0);
  while (bits.length % 8 !== 0) bits.push(0);
  const dataBytes = new Uint8Array(spec.totalData);
  const filled = bits.length >>> 3;
  for (let i = 0; i < filled; i++) {
    let v = 0;
    for (let b = 0; b < 8; b++) v = (v << 1) | bits[i * 8 + b];
    dataBytes[i] = v;
  }
  const pads = [0xec, 0x11];
  for (let i = filled; i < spec.totalData; i++) {
    dataBytes[i] = pads[(i - filled) & 1];
  }

  const blockLen = spec.totalData / spec.blocks;
  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  for (let b = 0; b < spec.blocks; b++) {
    const slice = dataBytes.slice(b * blockLen, (b + 1) * blockLen);
    dataBlocks.push(slice);
    ecBlocks.push(rsRemainder(slice, spec.ecPerBlock));
  }

  const out = new Uint8Array(spec.totalData + spec.blocks * spec.ecPerBlock);
  let ptr = 0;
  for (let i = 0; i < blockLen; i++) {
    for (let b = 0; b < spec.blocks; b++) out[ptr++] = dataBlocks[b][i];
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (let b = 0; b < spec.blocks; b++) out[ptr++] = ecBlocks[b][i];
  }
  return out;
}

function bchFormatBits(ecLevelBits: number, mask: number): number {
  const data = ((ecLevelBits << 3) | mask) & 0x1f;
  let rem = data << 10;
  for (let i = 14; i >= 10; i--) {
    if ((rem >>> i) & 1) rem ^= 0x537 << (i - 10);
  }
  return (((data << 10) | rem) ^ 0x5412) & 0x7fff;
}

function bchVersionBits(ver: number): number {
  let rem = ver << 12;
  for (let i = 17; i >= 12; i--) {
    if ((rem >>> i) & 1) rem ^= 0x1f25 << (i - 12);
  }
  return ((ver << 12) | rem) & 0x3ffff;
}

export function buildPairingQrCells(payloadText: string): QrMatrixModel {
  const rawBytes = new TextEncoder().encode(payloadText);
  const clipped = rawBytes.length > 230 ? rawBytes.slice(0, 230) : rawBytes;
  const spec =
    VERSION_SPECS.find((s) => clipped.length + 2 <= s.totalData) ??
    VERSION_SPECS[VERSION_SPECS.length - 1];

  const size = 17 + spec.ver * 4;
  const modules: boolean[][] = Array.from({ length: size }, () => Array(size).fill(false));
  const isFunc: boolean[][] = Array.from({ length: size }, () => Array(size).fill(false));

  const setFunc = (x: number, y: number, dark: boolean) => {
    if (x >= 0 && x < size && y >= 0 && y < size) {
      modules[y][x] = dark;
      isFunc[y][x] = true;
    }
  };

  const placeFinder = (ox: number, oy: number) => {
    for (let dy = -1; dy <= 7; dy++) {
      for (let dx = -1; dx <= 7; dx++) {
        const inOuter = dx >= 0 && dx <= 6 && dy >= 0 && dy <= 6;
        const onRing = dx === 0 || dx === 6 || dy === 0 || dy === 6;
        const inCore = dx >= 2 && dx <= 4 && dy >= 2 && dy <= 4;
        setFunc(ox + dx, oy + dy, inOuter && (onRing || inCore));
      }
    }
  };

  placeFinder(0, 0);
  placeFinder(size - 7, 0);
  placeFinder(0, size - 7);

  for (let i = 8; i < size - 8; i++) {
    setFunc(i, 6, i % 2 === 0);
    setFunc(6, i, i % 2 === 0);
  }

  for (const ay of spec.align) {
    for (const ax of spec.align) {
      if (
        (ax === 6 && ay === 6) ||
        (ax === 6 && ay === size - 7) ||
        (ax === size - 7 && ay === 6)
      ) {
        continue;
      }
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          setFunc(ax + dx, ay + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
  }

  // Reserve format info & dark module
  for (let i = 0; i <= 8; i++) {
    if (i !== 6) {
      setFunc(8, i, false);
      setFunc(i, 8, false);
    }
  }
  for (let i = 0; i < 8; i++) setFunc(size - 1 - i, 8, false);
  for (let i = 0; i < 7; i++) setFunc(8, size - 1 - i, false);
  setFunc(8, size - 8, true);

  if (spec.ver >= 7) {
    const vbits = bchVersionBits(spec.ver);
    for (let i = 0; i < 18; i++) {
      const bit = ((vbits >>> i) & 1) === 1;
      const a = size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      setFunc(b, a, bit);
      setFunc(a, b, bit);
    }
  }

  const codewords = encodeCodewords(clipped, spec);
  let bitIdx = 0;
  const totalBits = codewords.length * 8;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < size; vert++) {
      const upward = ((size - 1 - (right > 6 ? right : right + 1)) & 2) === 0;
      const y = upward ? size - 1 - vert : vert;
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        if (!isFunc[y][x]) {
          const dark =
            bitIdx < totalBits
              ? ((codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) === 1
              : false;
          bitIdx++;
          // Mask 0: (x + y) % 2 === 0
          modules[y][x] = ((x + y) & 1) === 0 ? !dark : dark;
        }
      }
    }
  }

  // Write Format Information (ECC Level L = 0b01, Mask = 0)
  const fmt = bchFormatBits(0b01, 0);
  const fbit = (i: number) => ((fmt >>> i) & 1) === 1;
  for (let i = 0; i <= 5; i++) modules[i][8] = fbit(i);
  modules[7][8] = fbit(6);
  modules[8][8] = fbit(7);
  modules[8][7] = fbit(8);
  for (let i = 9; i < 15; i++) modules[8][14 - i] = fbit(i);
  for (let i = 0; i < 8; i++) modules[8][size - 1 - i] = fbit(i);
  for (let i = 8; i < 15; i++) modules[size - 15 + i][8] = fbit(i);

  return { size, cells: modules };
}

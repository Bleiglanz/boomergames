import * as THREE from "three";

import type { BackgammonColorDto, BackgammonView } from "../wasm_bridge.js";

export interface BackgammonBoardCallbacks {
  readonly onSelectPoint: (point: number) => void;
  readonly onDragStep: (from: number, to: number) => void;
  readonly onQuickStep: (point: number) => void;
  readonly onClearSelection: () => void;
  readonly onUndoStep: () => void;
  readonly onConfirmTurn: () => void;
}

export const BACKGAMMON_WORLD_W = 16.4;
export const BACKGAMMON_WORLD_H = 11.4;

const BAR_POINT = 25;
const BEAR_OFF_POINT = 0;

const INTERIOR_Y = 4.7;
const TRIANGLE_LEN = 3.95;
const CHECKER_RADIUS = 0.42;
const CHECKER_HEIGHT = 0.16;
const BAR_X = -0.7;
const TRAY_X = 6.65;

function colToX(col: number): number {
  if (col < 6) {
    return -6.7 + col;
  }
  return 0.3 + (col - 6);
}

function pointToColTop(point: number, flipped: boolean): readonly [number, boolean] {
  if (!flipped) {
    if (point >= 13) {
      return [point - 13, true];
    }
    return [12 - point, false];
  }
  if (point <= 12) {
    return [12 - point, true];
  }
  return [point - 13, false];
}

function worldToPoint(wx: number, wy: number, flipped: boolean): number | null {
  if (Math.abs(wy) > INTERIOR_Y + 0.35) {
    return null;
  }
  // Right bear-off tray
  if (wx >= 5.95 && wx <= 7.55) {
    return BEAR_OFF_POINT;
  }
  // Center bar
  if (wx >= -1.25 && wx <= -0.15) {
    return BAR_POINT;
  }
  let col = -1;
  if (wx >= -7.25 && wx < -1.25) {
    col = Math.max(0, Math.min(5, Math.floor(wx + 7.2)));
  } else if (wx > -0.15 && wx <= 5.85) {
    col = 6 + Math.max(0, Math.min(5, Math.floor(wx + 0.2)));
  } else {
    return null;
  }
  const isTop = wy >= 0;
  if (!flipped) {
    return isTop ? 13 + col : 12 - col;
  }
  return isTop ? 12 - col : 13 + col;
}

function createBaizeTexture(): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 256;
  canvas.height = 256;
  const ctx = canvas.getContext("2d");
  if (ctx !== null) {
    ctx.fillStyle = "#1d4b32";
    ctx.fillRect(0, 0, 256, 256);
    for (let i = 0; i < 1800; i += 1) {
      const x = (i * 73) % 256;
      const y = (i * 137) % 256;
      ctx.fillStyle = i % 2 === 0 ? "rgba(255,255,255,0.025)" : "rgba(0,0,0,0.04)";
      ctx.fillRect(x, y, 2, 2);
    }
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.wrapS = THREE.RepeatWrapping;
  tex.wrapT = THREE.RepeatWrapping;
  tex.repeat.set(4, 3);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

function createTabletopTexture(): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 256;
  canvas.height = 256;
  const ctx = canvas.getContext("2d");
  if (ctx !== null) {
    ctx.fillStyle = "#241912";
    ctx.fillRect(0, 0, 256, 256);
    for (let y = 0; y < 256; y += 32) {
      ctx.fillStyle = y % 64 === 0 ? "#2b1d15" : "#201610";
      ctx.fillRect(0, y, 256, 30);
      ctx.fillStyle = "#140d09";
      ctx.fillRect(0, y + 30, 256, 2);
    }
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.wrapS = THREE.RepeatWrapping;
  tex.wrapT = THREE.RepeatWrapping;
  tex.repeat.set(8, 8);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

function createBoardShadowTexture(): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 256;
  canvas.height = 256;
  const ctx = canvas.getContext("2d");
  if (ctx !== null) {
    const grad = ctx.createRadialGradient(128, 128, 52, 128, 128, 124);
    grad.addColorStop(0, "rgba(0, 0, 0, 0.72)");
    grad.addColorStop(0.7, "rgba(0, 0, 0, 0.36)");
    grad.addColorStop(1, "rgba(0, 0, 0, 0.0)");
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, 256, 256);
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

function createLabelTexture(text: string, color: string, bg = "transparent"): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 96;
  canvas.height = 96;
  const ctx = canvas.getContext("2d");
  if (ctx !== null) {
    ctx.clearRect(0, 0, 96, 96);
    if (bg !== "transparent") {
      ctx.fillStyle = bg;
      ctx.beginPath();
      ctx.arc(48, 48, 36, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.fillStyle = color;
    ctx.font = "bold 42px Verdana, Tahoma, sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(text, 48, 50);
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

function createDieFaceTexture(
  face: number,
  isWhiteTurn: boolean,
  used: boolean,
): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 128;
  canvas.height = 128;
  const ctx = canvas.getContext("2d");
  if (ctx !== null) {
    ctx.fillStyle = isWhiteTurn
      ? used
        ? "#9c9484"
        : "#faf4e6"
      : used
        ? "#4a433d"
        : "#2a221d";
    ctx.fillRect(0, 0, 128, 128);
    ctx.strokeStyle = isWhiteTurn ? "#a08e6e" : "#705d4a";
    ctx.lineWidth = 6;
    ctx.strokeRect(4, 4, 120, 120);

    const pipColor = isWhiteTurn
      ? used
        ? "#5b554b"
        : "#1e1610"
      : used
        ? "#847a70"
        : "#f6ecd8";
    ctx.fillStyle = pipColor;

    const coords: Record<number, readonly (readonly [number, number])[]> = {
      1: [[64, 64]],
      2: [
        [34, 34],
        [94, 94],
      ],
      3: [
        [34, 34],
        [64, 64],
        [94, 94],
      ],
      4: [
        [34, 34],
        [94, 34],
        [34, 94],
        [94, 94],
      ],
      5: [
        [34, 34],
        [94, 34],
        [64, 64],
        [34, 94],
        [94, 94],
      ],
      6: [
        [34, 30],
        [94, 30],
        [34, 64],
        [94, 64],
        [34, 98],
        [94, 98],
      ],
    };
    const pips = coords[face] ?? coords[1]!;
    for (const [px, py] of pips) {
      ctx.beginPath();
      ctx.arc(px, py, 11.5, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

export class BackgammonScene {
  public readonly root = new THREE.Group();
  private readonly boardGroup = new THREE.Group();
  private readonly numbersGroup = new THREE.Group();
  private readonly highlightsGroup = new THREE.Group();
  private readonly piecesGroup = new THREE.Group();
  private readonly diceGroup = new THREE.Group();
  private readonly dragGroup = new THREE.Group();
  private readonly envGroup = new THREE.Group();

  private readonly ambientLight: THREE.AmbientLight;
  private readonly dirLight: THREE.DirectionalLight;

  private readonly callbacks: BackgammonBoardCallbacks;
  private latestView: BackgammonView | null = null;

  private readonly checkerGeo: THREE.CylinderGeometry;
  private readonly checkerGrooveGeo: THREE.RingGeometry;
  private readonly trayDiscGeo: THREE.BoxGeometry;
  private readonly whiteMat: THREE.MeshStandardMaterial;
  private readonly whiteRingMat: THREE.MeshBasicMaterial;
  private readonly blackMat: THREE.MeshStandardMaterial;
  private readonly blackRingMat: THREE.MeshBasicMaterial;

  private readonly badgeCache = new Map<string, THREE.CanvasTexture>();
  private readonly dieTexCache = new Map<string, THREE.CanvasTexture>();

  // Pointer drag + double-click state
  private dragFromPoint: number | null = null;
  private dragStartClientX = 0;
  private dragStartClientY = 0;
  private dragMoved = false;
  private dragMesh: THREE.Group | null = null;
  private lastClickPoint: number | null = null;
  private lastClickMs = 0;

  public constructor(callbacks: BackgammonBoardCallbacks) {
    this.callbacks = callbacks;

    this.ambientLight = new THREE.AmbientLight(0xfff4e0, 2.2);
    this.dirLight = new THREE.DirectionalLight(0xfff2d6, 0.9);
    this.dirLight.position.set(4, -5, 11);
    this.root.add(this.ambientLight, this.dirLight);

    // Classic lathed wooden checker geometry (Z-up in scene -> rotate Cylinder X by 90 deg)
    this.checkerGeo = new THREE.CylinderGeometry(
      CHECKER_RADIUS,
      CHECKER_RADIUS * 1.02,
      CHECKER_HEIGHT,
      30,
    );
    this.checkerGeo.rotateX(Math.PI / 2);
    this.checkerGrooveGeo = new THREE.RingGeometry(
      CHECKER_RADIUS * 0.56,
      CHECKER_RADIUS * 0.72,
      28,
    );
    this.trayDiscGeo = new THREE.BoxGeometry(0.84, 0.22, 0.22);

    this.whiteMat = new THREE.MeshStandardMaterial({
      color: 0xf4ead6,
      roughness: 0.34,
      metalness: 0.04,
    });
    this.whiteRingMat = new THREE.MeshBasicMaterial({
      color: 0xcab898,
      transparent: true,
      opacity: 0.75,
    });
    this.blackMat = new THREE.MeshStandardMaterial({
      color: 0x261d17,
      roughness: 0.38,
      metalness: 0.08,
    });
    this.blackRingMat = new THREE.MeshBasicMaterial({
      color: 0x6b5647,
      transparent: true,
      opacity: 0.75,
    });

    this.buildEnvironment();
    this.buildStaticBoard();

    this.root.add(
      this.envGroup,
      this.boardGroup,
      this.numbersGroup,
      this.highlightsGroup,
      this.piecesGroup,
      this.diceGroup,
      this.dragGroup,
    );
  }

  private buildEnvironment(): void {
    const tableMesh = new THREE.Mesh(
      new THREE.PlaneGeometry(48, 36),
      new THREE.MeshStandardMaterial({
        map: createTabletopTexture(),
        roughness: 0.78,
        metalness: 0.05,
      }),
    );
    tableMesh.position.set(0, 0, -0.42);

    const shadowMesh = new THREE.Mesh(
      new THREE.PlaneGeometry(18.6, 13.4),
      new THREE.MeshBasicMaterial({
        map: createBoardShadowTexture(),
        transparent: true,
        depthWrite: false,
      }),
    );
    shadowMesh.position.set(0, 0, -0.39);

    this.envGroup.add(tableMesh, shadowMesh);
    this.envGroup.visible = false;
  }

  private buildStaticBoard(): void {
    const frameMat = new THREE.MeshStandardMaterial({
      color: 0x4b2615,
      roughness: 0.55,
      metalness: 0.08,
    });
    const trimMat = new THREE.MeshStandardMaterial({
      color: 0xb68b4c,
      roughness: 0.35,
      metalness: 0.55,
    });
    const feltMat = new THREE.MeshStandardMaterial({
      map: createBaizeTexture(),
      roughness: 0.92,
      metalness: 0.0,
    });
    const trayMat = new THREE.MeshStandardMaterial({
      color: 0x163423,
      roughness: 0.9,
      metalness: 0.0,
    });

    // Solid mahogany cabinet base (visible depth in 3D!)
    const cabinet = new THREE.Mesh(new THREE.BoxGeometry(15.5, 10.5, 0.38), frameMat);
    cabinet.position.set(0, 0, -0.19);
    this.boardGroup.add(cabinet);

    // Emerald club felt bed (main playing area: x from -7.2 to +5.8, width 13.0)
    const felt = new THREE.Mesh(new THREE.PlaneGeometry(13.0, INTERIOR_Y * 2), feltMat);
    felt.position.set(-0.7, 0, 0.005);
    this.boardGroup.add(felt);

    // Recessed right bear-off tray (x from +6.1 to +7.2)
    const trayBed = new THREE.Mesh(new THREE.PlaneGeometry(1.1, INTERIOR_Y * 2), trayMat);
    trayBed.position.set(TRAY_X, 0, 0.005);
    this.boardGroup.add(trayBed);

    // Tray center divider separating top & bottom bear-off wells
    const trayDiv = new THREE.Mesh(new THREE.BoxGeometry(1.12, 0.24, 0.22), frameMat);
    trayDiv.position.set(TRAY_X, 0, 0.11);
    this.boardGroup.add(trayDiv);

    // Raised outer mahogany rails
    const railH = 0.28;
    const topRail = new THREE.Mesh(new THREE.BoxGeometry(15.5, 0.55, railH), frameMat);
    topRail.position.set(0, INTERIOR_Y + 0.275, railH / 2);
    const botRail = new THREE.Mesh(new THREE.BoxGeometry(15.5, 0.55, railH), frameMat);
    botRail.position.set(0, -(INTERIOR_Y + 0.275), railH / 2);
    const leftRail = new THREE.Mesh(new THREE.BoxGeometry(0.55, 10.5, railH), frameMat);
    leftRail.position.set(-7.475, 0, railH / 2);
    const rightRail = new THREE.Mesh(new THREE.BoxGeometry(0.55, 10.5, railH), frameMat);
    rightRail.position.set(7.475, 0, railH / 2);
    const trayWall = new THREE.Mesh(new THREE.BoxGeometry(0.3, INTERIOR_Y * 2, railH), frameMat);
    trayWall.position.set(5.95, 0, railH / 2);

    // Raised center bar with brass hinge inlays
    const barMesh = new THREE.Mesh(new THREE.BoxGeometry(1.0, INTERIOR_Y * 2, railH), frameMat);
    barMesh.position.set(BAR_X, 0, railH / 2);
    const hingeTop = new THREE.Mesh(new THREE.BoxGeometry(0.42, 0.18, 0.03), trimMat);
    hingeTop.position.set(BAR_X, 2.7, railH + 0.015);
    const hingeBot = new THREE.Mesh(new THREE.BoxGeometry(0.42, 0.18, 0.03), trimMat);
    hingeBot.position.set(BAR_X, -2.7, railH + 0.015);

    this.boardGroup.add(topRail, botRail, leftRail, rightRail, trayWall, barMesh, hingeTop, hingeBot);

    // 24 inlaid alternating Cream & Mahogany-Red triangular points
    const lightTriMat = new THREE.MeshStandardMaterial({
      color: 0xe6d5b8,
      roughness: 0.72,
      metalness: 0.02,
    });
    const darkTriMat = new THREE.MeshStandardMaterial({
      color: 0x912d22,
      roughness: 0.72,
      metalness: 0.02,
    });

    for (let col = 0; col < 12; col += 1) {
      const cx = colToX(col);

      // Top triangle pointing down
      const topShape = new THREE.Shape();
      topShape.moveTo(-0.46, 0);
      topShape.lineTo(0.46, 0);
      topShape.lineTo(0, -TRIANGLE_LEN);
      topShape.closePath();
      const topTri = new THREE.Mesh(
        new THREE.ShapeGeometry(topShape),
        col % 2 === 0 ? darkTriMat : lightTriMat,
      );
      topTri.position.set(cx, INTERIOR_Y, 0.014);
      this.boardGroup.add(topTri);

      // Bottom triangle pointing up
      const botShape = new THREE.Shape();
      botShape.moveTo(-0.46, 0);
      botShape.lineTo(0.46, 0);
      botShape.lineTo(0, TRIANGLE_LEN);
      botShape.closePath();
      const botTri = new THREE.Mesh(
        new THREE.ShapeGeometry(botShape),
        col % 2 === 0 ? lightTriMat : darkTriMat,
      );
      botTri.position.set(cx, -INTERIOR_Y, 0.014);
      this.boardGroup.add(botTri);
    }
  }

  public set3DVisualBlend(blend: number): void {
    const t = Math.max(0, Math.min(1, blend));
    this.envGroup.visible = t > 0.01;
    this.ambientLight.intensity = 2.2 - t * 0.8;
    this.dirLight.intensity = 0.9 + t * 0.9;
  }

  public sync(view: BackgammonView): void {
    this.latestView = view;
    this.rebuildNumbers(view);
    this.rebuildHighlights(view);
    this.rebuildPieces(view);
    this.rebuildDice(view);
  }

  private getBadgeTexture(text: string, color: string, bg = "transparent"): THREE.CanvasTexture {
    const key = `${text}|${color}|${bg}`;
    let tex = this.badgeCache.get(key);
    if (tex === undefined) {
      tex = createLabelTexture(text, color, bg);
      this.badgeCache.set(key, tex);
    }
    return tex;
  }

  private getDieTexture(face: number, isWhite: boolean, used: boolean): THREE.CanvasTexture {
    const key = `${face}|${isWhite ? "w" : "b"}|${used ? "u" : "a"}`;
    let tex = this.dieTexCache.get(key);
    if (tex === undefined) {
      tex = createDieFaceTexture(face, isWhite, used);
      this.dieTexCache.set(key, tex);
    }
    return tex;
  }

  private rebuildNumbers(view: BackgammonView): void {
    this.numbersGroup.clear();
    if (!view.showPointNumbers) {
      return;
    }
    const geo = new THREE.PlaneGeometry(0.48, 0.48);
    for (let point = 1; point <= 24; point += 1) {
      const [col, isTop] = pointToColTop(point, view.flipped);
      const cx = colToX(col);
      const cy = isTop ? INTERIOR_Y + 0.275 : -(INTERIOR_Y + 0.275);
      const mat = new THREE.MeshBasicMaterial({
        map: this.getBadgeTexture(String(point), "#f2e2c2"),
        transparent: true,
        depthWrite: false,
      });
      const mesh = new THREE.Mesh(geo, mat);
      mesh.position.set(cx, cy, 0.305);
      this.numbersGroup.add(mesh);
    }
  }

  private rebuildHighlights(view: BackgammonView): void {
    this.highlightsGroup.clear();

    // 1. Highlight last opponent turn steps subtly in warm amber
    for (const step of view.state.lastTurnSteps) {
      if (step.to >= 1 && step.to <= 24) {
        const [col, isTop] = pointToColTop(step.to, view.flipped);
        const cx = colToX(col);
        const ring = new THREE.Mesh(
          new THREE.RingGeometry(0.32, 0.44, 24),
          new THREE.MeshBasicMaterial({
            color: 0xf4c430,
            transparent: true,
            opacity: 0.36,
            depthWrite: false,
          }),
        );
        ring.position.set(cx, isTop ? INTERIOR_Y - 0.48 : -(INTERIOR_Y - 0.48), 0.025);
        this.highlightsGroup.add(ring);
      }
    }

    // 2. Highlight selectable origin points with a soft gold rim at their base
    const selectableSet = new Set(view.selectablePoints);
    for (const pt of selectableSet) {
      if (pt === BAR_POINT) {
        const barGlow = new THREE.Mesh(
          new THREE.PlaneGeometry(0.92, 1.35),
          new THREE.MeshBasicMaterial({
            color: view.selectedPoint === BAR_POINT ? 0xffe066 : 0xf4c430,
            transparent: true,
            opacity: view.selectedPoint === BAR_POINT ? 0.45 : 0.22,
            depthWrite: false,
          }),
        );
        const isWhiteTurn = view.state.turn === "white";
        const barY = (isWhiteTurn !== view.flipped) ? -1.1 : 1.1;
        barGlow.position.set(BAR_X, barY, 0.295);
        this.highlightsGroup.add(barGlow);
      } else if (pt >= 1 && pt <= 24) {
        const [col, isTop] = pointToColTop(pt, view.flipped);
        const cx = colToX(col);
        const isSelected = view.selectedPoint === pt;
        const glow = new THREE.Mesh(
          new THREE.PlaneGeometry(0.92, TRIANGLE_LEN),
          new THREE.MeshBasicMaterial({
            color: isSelected ? 0xffe066 : 0xf4c430,
            transparent: true,
            opacity: isSelected ? 0.34 : 0.13,
            depthWrite: false,
          }),
        );
        glow.position.set(
          cx,
          isTop ? INTERIOR_Y - TRIANGLE_LEN / 2 : -(INTERIOR_Y - TRIANGLE_LEN / 2),
          0.022,
        );
        this.highlightsGroup.add(glow);
      }
    }

    // 3. Highlight legal destination targets for the currently selected point in bright emerald
    for (const target of view.highlightedTargets) {
      if (target === BEAR_OFF_POINT) {
        const isWhiteTurn = view.state.turn === "white";
        const bottomTray = isWhiteTurn !== view.flipped;
        const trayGlow = new THREE.Mesh(
          new THREE.PlaneGeometry(1.06, INTERIOR_Y - 0.15),
          new THREE.MeshBasicMaterial({
            color: 0x3ee68a,
            transparent: true,
            opacity: 0.42,
            depthWrite: false,
          }),
        );
        trayGlow.position.set(
          TRAY_X,
          bottomTray ? -(INTERIOR_Y / 2 + 0.08) : INTERIOR_Y / 2 + 0.08,
          0.03,
        );
        this.highlightsGroup.add(trayGlow);
      } else if (target >= 1 && target <= 24) {
        const [col, isTop] = pointToColTop(target, view.flipped);
        const cx = colToX(col);
        const targetGlow = new THREE.Mesh(
          new THREE.PlaneGeometry(0.92, TRIANGLE_LEN),
          new THREE.MeshBasicMaterial({
            color: 0x3ee68a,
            transparent: true,
            opacity: 0.32,
            depthWrite: false,
          }),
        );
        targetGlow.position.set(
          cx,
          isTop ? INTERIOR_Y - TRIANGLE_LEN / 2 : -(INTERIOR_Y - TRIANGLE_LEN / 2),
          0.028,
        );
        const dot = new THREE.Mesh(
          new THREE.CircleGeometry(0.24, 24),
          new THREE.MeshBasicMaterial({
            color: 0x4fffa0,
            transparent: true,
            opacity: 0.92,
            depthWrite: false,
          }),
        );
        dot.position.set(
          cx,
          isTop ? INTERIOR_Y - TRIANGLE_LEN + 0.36 : -(INTERIOR_Y - TRIANGLE_LEN + 0.36),
          0.035,
        );
        this.highlightsGroup.add(targetGlow, dot);
      }
    }
  }

  private createCheckerMesh(color: BackgammonColorDto): THREE.Group {
    const g = new THREE.Group();
    const disc = new THREE.Mesh(
      this.checkerGeo,
      color === "white" ? this.whiteMat : this.blackMat,
    );
    const groove = new THREE.Mesh(
      this.checkerGrooveGeo,
      color === "white" ? this.whiteRingMat : this.blackRingMat,
    );
    groove.position.z = CHECKER_HEIGHT / 2 + 0.004;
    g.add(disc, groove);
    return g;
  }

  private rebuildPieces(view: BackgammonView): void {
    this.piecesGroup.clear();

    // 1. Points 1..=24
    for (let point = 1; point <= 24; point += 1) {
      const signed = view.previewPoints[point - 1] ?? 0;
      if (signed === 0) {
        continue;
      }
      const color: BackgammonColorDto = signed > 0 ? "white" : "black";
      const count = Math.abs(signed);
      const [col, isTop] = pointToColTop(point, view.flipped);
      const cx = colToX(col);
      const dir = isTop ? -1 : 1;
      const startY = isTop ? INTERIOR_Y - 0.48 : -(INTERIOR_Y - 0.48);
      const visibleCount = Math.min(count, 5);
      const spacing = 0.78;

      for (let i = 0; i < visibleCount; i += 1) {
        const checker = this.createCheckerMesh(color);
        checker.position.set(cx, startY + dir * i * spacing, CHECKER_HEIGHT / 2 + 0.015);
        this.piecesGroup.add(checker);
      }

      if (count > 5) {
        const badge = new THREE.Mesh(
          new THREE.PlaneGeometry(0.62, 0.62),
          new THREE.MeshBasicMaterial({
            map: this.getBadgeTexture(
              String(count),
              color === "white" ? "#1e1610" : "#faf0d8",
              color === "white" ? "rgba(244, 196, 48, 0.92)" : "rgba(180, 128, 42, 0.92)",
            ),
            transparent: true,
            depthWrite: false,
          }),
        );
        badge.position.set(
          cx,
          startY + dir * (visibleCount - 1) * spacing,
          CHECKER_HEIGHT + 0.03,
        );
        this.piecesGroup.add(badge);
      }
    }

    // 2. Bar checkers ([White, Black])
    const barColors: readonly [BackgammonColorDto, number][] = [
      ["white", view.previewBar[0]],
      ["black", view.previewBar[1]],
    ];
    for (const [color, count] of barColors) {
      if (count <= 0) {
        continue;
      }
      // Put White's bar checkers on lower half when unflipped, upper half when flipped (and vice versa for Black)
      const isBottomBar = (color === "white") !== view.flipped;
      const baseY = isBottomBar ? -0.9 : 0.9;
      const dir = isBottomBar ? -1 : 1;
      const visible = Math.min(count, 4);
      for (let i = 0; i < visible; i += 1) {
        const checker = this.createCheckerMesh(color);
        checker.position.set(BAR_X, baseY + dir * i * 0.62, 0.28 + CHECKER_HEIGHT / 2);
        this.piecesGroup.add(checker);
      }
      if (count > 1) {
        const badge = new THREE.Mesh(
          new THREE.PlaneGeometry(0.56, 0.56),
          new THREE.MeshBasicMaterial({
            map: this.getBadgeTexture(
              String(count),
              "#1c140e",
              "rgba(244, 196, 48, 0.94)",
            ),
            transparent: true,
            depthWrite: false,
          }),
        );
        badge.position.set(BAR_X, baseY + dir * (visible - 1) * 0.62, 0.28 + CHECKER_HEIGHT + 0.02);
        this.piecesGroup.add(badge);
      }
    }

    // 3. Bear-off tray stacks ([White, Black])
    const offColors: readonly [BackgammonColorDto, number][] = [
      ["white", view.previewOff[0]],
      ["black", view.previewOff[1]],
    ];
    for (const [color, count] of offColors) {
      if (count <= 0) {
        continue;
      }
      const isBottomTray = (color === "white") !== view.flipped;
      const startY = isBottomTray ? -INTERIOR_Y + 0.22 : INTERIOR_Y - 0.22;
      const dir = isBottomTray ? 1 : -1;
      const mat = color === "white" ? this.whiteMat : this.blackMat;
      for (let i = 0; i < Math.min(count, 15); i += 1) {
        const disc = new THREE.Mesh(this.trayDiscGeo, mat);
        disc.position.set(TRAY_X, startY + dir * i * 0.275, 0.13);
        this.piecesGroup.add(disc);
      }
    }
  }

  private rebuildDice(view: BackgammonView): void {
    this.diceGroup.clear();
    const [d1, d2] = view.state.dice;
    const isDouble = d1 === d2;
    const isWhiteTurn = view.state.turn === "white";

    // Build displayed dice list (2 for normal, 4 for doubles) and mark used ones!
    const allDice = isDouble ? [d1, d1, d1, d1] : [d1, d2];
    const remPool = [...view.remainingDice];
    const usedFlags: boolean[] = allDice.map((face) => {
      const idx = remPool.indexOf(face);
      if (idx >= 0) {
        remPool.splice(idx, 1);
        return false;
      }
      return true;
    });

    // Place dice neatly in the right-side center gutter (or left if Black's turn for clarity)
    const centerX = isWhiteTurn ? 2.8 : -4.2;
    const spacing = isDouble ? 0.92 : 1.05;
    const startX = centerX - ((allDice.length - 1) * spacing) / 2;
    const dieSize = isDouble ? 0.68 : 0.78;
    const dieGeo = new THREE.BoxGeometry(dieSize, dieSize, dieSize);

    for (let i = 0; i < allDice.length; i += 1) {
      const face = allDice[i] ?? 1;
      const used = usedFlags[i] ?? false;
      const tex = this.getDieTexture(face, isWhiteTurn, used);
      const mat = new THREE.MeshStandardMaterial({
        map: tex,
        roughness: 0.35,
        metalness: 0.05,
        transparent: used,
        opacity: used ? 0.48 : 1.0,
      });
      const dieMesh = new THREE.Mesh(dieGeo, mat);
      dieMesh.position.set(startX + i * spacing, 0, dieSize / 2 + 0.02);
      // Slight natural organic tilt on Z so dice look freshly rolled
      dieMesh.rotation.z = ((i % 2 === 0 ? 1 : -1) * (face % 3) * 0.06);
      this.diceGroup.add(dieMesh);
    }
  }

  public isDragActive(): boolean {
    return this.dragFromPoint !== null;
  }

  public cancelDrag(): void {
    this.dragFromPoint = null;
    this.dragMoved = false;
    if (this.dragMesh !== null) {
      this.dragGroup.remove(this.dragMesh);
      this.dragMesh = null;
    }
  }

  public handlePointerDown(wx: number, wy: number, clientX: number, clientY: number): void {
    const view = this.latestView;
    if (view === null) {
      return;
    }
    const point = worldToPoint(wx, wy, view.flipped);
    if (point === null) {
      this.callbacks.onClearSelection();
      return;
    }

    // If a destination target is already highlighted, let pointerUp complete the click-move cleanly
    if (view.selectablePoints.includes(point) && !view.highlightedTargets.includes(point)) {
      this.dragFromPoint = point;
      this.dragStartClientX = clientX;
      this.dragStartClientY = clientY;
      this.dragMoved = false;
    } else {
      this.dragFromPoint = null;
      this.dragMoved = false;
    }
  }

  public handlePointerMove(wx: number, wy: number, clientX: number, clientY: number): void {
    const view = this.latestView;
    if (this.dragFromPoint === null || view === null) {
      return;
    }
    const distPx = Math.hypot(clientX - this.dragStartClientX, clientY - this.dragStartClientY);
    if (!this.dragMoved && distPx > 8) {
      this.dragMoved = true;
      // Show destinations immediately while dragging!
      if (view.selectedPoint !== this.dragFromPoint) {
        this.callbacks.onSelectPoint(this.dragFromPoint);
      }
      this.dragMesh = this.createCheckerMesh(view.state.turn);
      this.dragMesh.scale.set(1.08, 1.08, 1.08);
      this.dragGroup.add(this.dragMesh);
    }
    if (this.dragMoved && this.dragMesh !== null) {
      this.dragMesh.position.set(wx, wy, 0.55);
    }
  }

  public handlePointerUp(wx: number, wy: number): void {
    const view = this.latestView;
    if (view === null) {
      this.cancelDrag();
      return;
    }
    const dropPoint = worldToPoint(wx, wy, view.flipped);

    if (this.dragMoved && this.dragFromPoint !== null) {
      const from = this.dragFromPoint;
      this.cancelDrag();
      if (dropPoint !== null && dropPoint !== from) {
        this.callbacks.onDragStep(from, dropPoint);
      }
      return;
    }

    this.cancelDrag();

    if (dropPoint === null) {
      this.callbacks.onClearSelection();
      return;
    }

    // Double-click convenience: clicking the same selectable point twice within 320ms quick-moves it!
    const now = performance.now();
    if (
      this.lastClickPoint === dropPoint &&
      now - this.lastClickMs < 320 &&
      view.selectablePoints.includes(dropPoint)
    ) {
      this.lastClickPoint = null;
      this.lastClickMs = 0;
      this.callbacks.onQuickStep(dropPoint);
      return;
    }

    this.lastClickPoint = dropPoint;
    this.lastClickMs = now;
    this.callbacks.onSelectPoint(dropPoint);
  }

  public handleKeyDown(key: string): boolean {
    if (key === "Escape") {
      this.callbacks.onClearSelection();
      return true;
    }
    if (key === "Backspace" || key === "z" || key === "Z") {
      this.callbacks.onUndoStep();
      return true;
    }
    if (key === "Enter" || key === " ") {
      this.callbacks.onConfirmTurn();
      return true;
    }
    return false;
  }
}

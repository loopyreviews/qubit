// Crop a new profile picture: drag to move, the slider or the wheel to zoom, a circle showing
// what stays. Saves a 512×512 WebP (JPEG where the browser can't encode WebP), under the server's
// 512 KB limit.
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { Button } from "./controls.tsx";
import { Modal } from "./overlay.tsx";

const STAGE = 300;
const OUT = 512;
const MAX_BYTES = 500 * 1024;
const MAX_ZOOM = 4;

interface View {
  zoom: number;
  x: number;
  y: number;
}

/** The picture's encoded bytes, ready for PUT /account/avatar. */
export interface CroppedPicture {
  contentType: "image/webp" | "image/jpeg";
  data: string;
}

export function AvatarCrop({
  src,
  onCancel,
  onSave,
}: {
  /** A data: URL of the chosen file (the dashboard's CSP allows data: images, not blob:). */
  src: string;
  onCancel: () => void;
  onSave: (pic: CroppedPicture) => Promise<string | null>;
}) {
  const [img, setImg] = useState<HTMLImageElement | null>(null);
  const [view, setView] = useState<View>({ zoom: 1, x: 0, y: 0 });
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);

  useEffect(() => {
    const el = new Image();
    el.onload = () => {
      setImg(el);
      const base = STAGE / Math.min(el.naturalWidth, el.naturalHeight);
      setView({ zoom: 1, x: (STAGE - el.naturalWidth * base) / 2, y: (STAGE - el.naturalHeight * base) / 2 });
    };
    el.onerror = () => setError("That file isn't a picture this browser can open. Try a PNG or JPEG.");
    el.src = src;
  }, [src]);

  const base = img ? STAGE / Math.min(img.naturalWidth, img.naturalHeight) : 1;

  // Keep the picture covering the circle's square, whatever the zoom.
  const clamp = useCallback(
    (v: View): View => {
      if (!img) {
        return v;
      }
      const w = img.naturalWidth * base * v.zoom;
      const h = img.naturalHeight * base * v.zoom;
      return { zoom: v.zoom, x: Math.min(0, Math.max(STAGE - w, v.x)), y: Math.min(0, Math.max(STAGE - h, v.y)) };
    },
    [img, base],
  );

  // Zoom about the stage's centre, so what's in the middle stays there.
  const zoomTo = useCallback(
    (z: number) =>
      setView((v) => {
        const zoom = Math.min(MAX_ZOOM, Math.max(1, z));
        const k = zoom / v.zoom;
        const c = STAGE / 2;
        return clamp({ zoom, x: c - (c - v.x) * k, y: c - (c - v.y) * k });
      }),
    [clamp],
  );

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY };
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) {
      return;
    }
    const dx = e.clientX - d.x;
    const dy = e.clientY - d.y;
    drag.current = { id: d.id, x: e.clientX, y: e.clientY };
    setView((v) => clamp({ ...v, x: v.x + dx, y: v.y + dy }));
  };
  const onPointerUp = () => {
    drag.current = null;
  };

  const stage = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = stage.current;
    if (!el) {
      return;
    }
    // Not React's onWheel: that listener is passive, so it can't stop the page scrolling.
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      setView((v) => {
        const zoom = Math.min(MAX_ZOOM, Math.max(1, v.zoom * Math.exp(-e.deltaY * 0.002)));
        const k = zoom / v.zoom;
        const r = el.getBoundingClientRect();
        const cx = e.clientX - r.left;
        const cy = e.clientY - r.top;
        return clamp({ zoom, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k });
      });
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [clamp]);

  const onKey = (e: React.KeyboardEvent) => {
    const step = e.shiftKey ? 24 : 6;
    const moves: Record<string, [number, number]> = { ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] };
    const m = moves[e.key];
    if (m) {
      e.preventDefault();
      setView((v) => clamp({ ...v, x: v.x + m[0], y: v.y + m[1] }));
    }
  };

  const save = async () => {
    if (!img) {
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const pic = await encode(img, view, base);
      const problem = await onSave(pic);
      if (problem) {
        setError(problem);
      }
    } catch {
      setError("Couldn't prepare the picture. Try another file.");
    } finally {
      setSaving(false);
    }
  };

  const w = img ? img.naturalWidth * base * view.zoom : 0;
  const h = img ? img.naturalHeight * base * view.zoom : 0;
  return (
    <Modal
      open
      onClose={onCancel}
      title="Crop picture"
      width={380}
      footer={
        <>
          <Button onClick={onCancel}>Cancel</Button>
          <Button tone="primary" busy={saving} disabled={!img} onClick={save}>
            Save
          </Button>
        </>
      }
    >
      <div className="crop">
        <div
          ref={stage}
          className="crop-stage"
          style={{ width: STAGE, height: STAGE }}
          tabIndex={0}
          role="application"
          aria-label="Picture position. Drag or use the arrow keys to move it."
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
          onKeyDown={onKey}
        >
          {img ? <img src={src} alt="" draggable={false} style={{ width: w, height: h, transform: `translate(${view.x}px, ${view.y}px)` }} /> : null}
          <div className="crop-ring" aria-hidden="true" />
        </div>
        <input
          className="crop-zoom"
          type="range"
          min={1}
          max={MAX_ZOOM}
          step={0.01}
          value={view.zoom}
          onChange={(e) => zoomTo(Number(e.target.value))}
          aria-label="Zoom"
          disabled={!img}
        />
        {error ? <p className="field-error">{error}</p> : null}
      </div>
    </Modal>
  );
}

async function encode(img: HTMLImageElement, v: View, base: number): Promise<CroppedPicture> {
  const scale = base * v.zoom;
  const canvas = document.createElement("canvas");
  canvas.width = OUT;
  canvas.height = OUT;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("no canvas");
  }
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(img, -v.x / scale, -v.y / scale, STAGE / scale, STAGE / scale, 0, 0, OUT, OUT);
  for (const quality of [0.9, 0.8, 0.7, 0.55, 0.4]) {
    let blob = await toBlob(canvas, "image/webp", quality);
    // Safari encodes WebP as PNG, which is far bigger: use JPEG there.
    if (!blob || blob.type !== "image/webp") {
      blob = await toBlob(canvas, "image/jpeg", quality);
    }
    if (blob && blob.size <= MAX_BYTES && (blob.type === "image/webp" || blob.type === "image/jpeg")) {
      return { contentType: blob.type, data: await toBase64(blob) };
    }
  }
  throw new Error("too large");
}

function toBlob(canvas: HTMLCanvasElement, type: string, quality: number) {
  return new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, type, quality));
}

async function toBase64(blob: Blob) {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(s);
}

/** Reads a chosen file as a data: URL for the crop, or says why it can't. */
export function readPicture(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    if (!file.type.startsWith("image/")) {
      reject(new Error("Choose a picture: PNG, JPEG, WebP or GIF."));
      return;
    }
    if (file.size > 20 * 1024 * 1024) {
      reject(new Error("That picture is over 20 MB. Choose a smaller one."));
      return;
    }
    const r = new FileReader();
    r.onload = () => resolve(String(r.result));
    r.onerror = () => reject(new Error("Couldn't read that file."));
    r.readAsDataURL(file);
  });
}

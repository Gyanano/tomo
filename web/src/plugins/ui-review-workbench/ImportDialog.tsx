import { useRef, useState } from "react";
import { ImageSquare, Plus } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogTrigger,
  DialogHeader,
  DialogTitle,
  DialogContent,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { toast } from "@/components/ui/sonner";

type Screenshot = { name: string; src: string; fingerprint: string };
export type Pair = { before: Screenshot; after: Screenshot };

export async function readScreenshot(file: File): Promise<Screenshot> {
  const bytes = new Uint8Array(await file.slice(0, 8).arrayBuffer());
  const matches = (signature: number[]) =>
    signature.every((byte, i) => bytes[i] === byte);
  if (
    !(
      file.type === "image/png" && matches([137, 80, 78, 71, 13, 10, 26, 10])
    ) &&
    !(file.type === "image/jpeg" && matches([255, 216, 255]))
  )
    throw new Error();
  const src = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = reject;
    reader.readAsDataURL(file);
  });
  const image = new Image();
  image.src = src;
  await image.decode();
  // Only the content identifier is used for review status. No file data is persisted.
  const hash = await crypto.subtle.digest("SHA-256", await file.arrayBuffer());
  const fingerprint = Array.from(new Uint8Array(hash), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  return { name: file.name, src, fingerprint };
}

function FilePicker({
  side,
  file,
  onPick,
}: {
  side: keyof Pair;
  file?: Screenshot;
  onPick: (file: File) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  const { t } = useI18n();
  const label = t(side === "before" ? "review.before" : "review.after");
  return (
    <div className="min-w-0 flex-1">
      {/* shadcn-file-input */}
      <input
        type="file"
        className="hidden"
        accept="image/png,image/jpeg"
        ref={ref}
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = "";
          if (file) onPick(file);
        }}
      />
      <Button
        variant="outline"
        className="h-40 w-full flex-col gap-2 rounded-xl border-dashed"
        onClick={() => ref.current?.click()}
      >
        {file ? (
          <img
            src={file.src}
            alt={file.name}
            className="h-24 w-full object-contain"
          />
        ) : (
          <ImageSquare size={24} />
        )}
        {label}
        {file && (
          <span className="max-w-full truncate text-muted-foreground">
            {file.name}
          </span>
        )}
      </Button>
    </div>
  );
}

export function ImportDialog({ onAdd }: { onAdd: (pair: Pair) => void }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [files, setFiles] = useState<Partial<Pair>>({});
  const versions = useRef({ before: 0, after: 0 });
  function changeOpen(next: boolean) {
    setOpen(next);
    setFiles({});
    versions.current.before++;
    versions.current.after++;
  }
  async function pick(side: keyof Pair, file: File) {
    const version = ++versions.current[side];
    setFiles((prev) => ({ ...prev, [side]: undefined }));
    try {
      const screenshot = await readScreenshot(file);
      if (versions.current[side] === version)
        setFiles((prev) => ({ ...prev, [side]: screenshot }));
    } catch {
      if (versions.current[side] === version) toast.error(t("review.invalid"));
    }
  }
  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <Button variant="outline" className="w-full rounded-lg">
          <Plus size={14} />
          {t("review.import")}
        </Button>
      </DialogTrigger>
      <DialogContent className="rounded-2xl">
        <DialogHeader>
          <DialogTitle>{t("review.import")}</DialogTitle>
          <DialogDescription>{t("review.local")}</DialogDescription>
        </DialogHeader>
        <div className="flex gap-3 p-5">
          {(["before", "after"] as const).map((side) => (
            <FilePicker
              key={side}
              side={side}
              file={files[side]}
              onPick={(file) => void pick(side, file)}
            />
          ))}
        </div>
        <DialogFooter>
          <Button variant="ghost" onClick={() => changeOpen(false)}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="default"
            disabled={!files.before || !files.after}
            onClick={() => {
              if (!files.before || !files.after) return;
              onAdd({ before: files.before, after: files.after });
              changeOpen(false);
            }}
          >
            {t("review.import")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

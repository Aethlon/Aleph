import * as React from 'react';
import { type CSSProperties, type ReactNode } from 'react';
import './patterns.css';

export interface DropzoneProps {
  onFiles: (files: File[]) => void;
  accept?: string;
  multiple?: boolean;
  disabled?: boolean;
  children?: ReactNode;
  /** Accessible name for the hidden file input. */
  label?: string;
  style?: CSSProperties;
}

/** Drag-and-drop + click file target over one hidden native input. */
export function Dropzone({
  onFiles,
  accept,
  multiple = true,
  disabled = false,
  children,
  label = 'Choose files',
  style,
}: DropzoneProps) {
  const [active, setActive] = React.useState(false);
  const inputRef = React.useRef<HTMLInputElement>(null);

  const emit = (list: FileList | null) => {
    if (!list || list.length === 0) return;
    onFiles(Array.from(list));
  };

  return (
    <div
      className="haru-dropzone"
      data-active={active}
      data-disabled={disabled}
      role="button"
      tabIndex={disabled ? -1 : 0}
      aria-label={label}
      aria-disabled={disabled}
      onClick={() => {
        if (!disabled) inputRef.current?.click();
      }}
      onKeyDown={(event) => {
        if (!disabled && (event.key === 'Enter' || event.key === ' ')) {
          event.preventDefault();
          inputRef.current?.click();
        }
      }}
      onDragOver={(event) => {
        if (disabled) return;
        event.preventDefault();
        setActive(true);
      }}
      onDragLeave={() => setActive(false)}
      onDrop={(event) => {
        if (disabled) return;
        event.preventDefault();
        setActive(false);
        emit(event.dataTransfer.files);
      }}
      style={style}
    >
      <input
        ref={inputRef}
        type="file"
        hidden
        accept={accept}
        multiple={multiple}
        disabled={disabled}
        onChange={(event) => {
          emit(event.target.files);
          event.target.value = '';
        }}
      />
      {children ?? 'Drop files here, or click to browse'}
    </div>
  );
}

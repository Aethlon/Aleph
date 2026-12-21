import * as React from "react";
import { cn } from "../../../lib/utils";
import "./input.css";

export interface InputProps extends React.InputHTMLAttributes<HTMLInputElement> {
  label?: string;
  error?: string;
  icon?: React.ReactNode;
  /** `bare` keeps the row but drops the shell, for search fields inside menus. */
  variant?: "default" | "bare";
}

/**
 * Text field with an optional label, leading icon and error message.
 *
 * The shell is one hairline control; focus and invalid states are owned by
 * `input.css` (`:focus-within`, `[data-invalid]`) instead of React state, so
 * the field never re-renders just to change its border.
 */
export function Input({
  className,
  label,
  error,
  icon,
  variant = "default",
  id,
  "aria-describedby": describedBy,
  ...props
}: InputProps) {
  const generatedId = React.useId();
  const inputId = id ?? generatedId;
  const errorId = error ? `${inputId}-error` : undefined;
  const describedByIds = [describedBy, errorId].filter(Boolean).join(" ") || undefined;

  return (
    <div
      className={cn(
        "haru-input",
        variant === "bare" && "haru-input--bare",
        className,
      )}
    >
      {label && (
        <label htmlFor={inputId} className="haru-input-label">
          {label}
        </label>
      )}
      <div className="haru-input-shell" data-invalid={error ? "true" : undefined}>
        {icon && (
          <span className="haru-input-icon" aria-hidden="true">
            {icon}
          </span>
        )}
        <input
          id={inputId}
          className="haru-input-field"
          aria-invalid={error ? true : undefined}
          aria-describedby={describedByIds}
          {...props}
        />
      </div>
      {error && (
        <span id={errorId} className="haru-input-error" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

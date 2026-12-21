import * as React from 'react';
import { Label } from './Label';
import { cx } from './_control';
import './form.css';

export interface FormFieldContextValue {
  controlId: string;
  invalid: boolean;
  required: boolean;
  disabled: boolean;
  descriptionId?: string;
  errorId?: string;
  /** Ids a control should put in `aria-describedby`. */
  describedBy?: string;
}

const FormFieldContext = React.createContext<FormFieldContextValue | null>(null);

/** Read the ids/state of the enclosing `FormField` to wire a control. */
export function useFormField(): FormFieldContextValue {
  const context = React.useContext(FormFieldContext);
  if (!context) throw new Error('useFormField must be used inside a FormField');
  return context;
}

export interface FormProps extends React.FormHTMLAttributes<HTMLFormElement> {
  /** Accessible name for the form when it has no visible heading. */
  label?: string;
}

/** A form element with the package's layout and a no-validate default. */
export const Form = React.forwardRef<HTMLFormElement, FormProps>(
  ({ label, className, noValidate = true, ...props }, ref) => (
    <form
      ref={ref}
      noValidate={noValidate}
      aria-label={label}
      className={cx('haru-form', className)}
      {...props}
    />
  ),
);
Form.displayName = 'Form';

export interface FormFieldProps {
  label: React.ReactNode;
  /**
   * A control, or a render function receiving the ids/state to wire onto it.
   */
  children:
    | React.ReactNode
    | ((field: FormFieldContextValue) => React.ReactNode);
  description?: React.ReactNode;
  error?: React.ReactNode;
  required?: boolean;
  disabled?: boolean;
  /** Id of the control. Generated when omitted. */
  htmlFor?: string;
  /** Stacked by default; `row` puts the control on the right like SettingRow. */
  layout?: 'stack' | 'row';
  className?: string;
  style?: React.CSSProperties;
}

/**
 * Label + control + description + error, with ids wired for assistive tech.
 *
 * Upstream shadcn `Form` depends on react-hook-form; HARU forms use plain
 * state, so this is a HARU-owned field wrapper. It composes `Label` and
 * whatever control is passed (typically `Input`), and offers the same
 * label/description/error layout without importing the `SettingRow` pattern
 * (primitives never import patterns).
 */
export function FormField({
  label,
  children,
  description,
  error,
  required = false,
  disabled = false,
  htmlFor,
  layout = 'stack',
  className,
  style,
}: FormFieldProps) {
  const generated = React.useId();
  const controlId = htmlFor ?? `${generated}-control`;
  const descriptionId = description ? `${generated}-description` : undefined;
  const errorId = error ? `${generated}-error` : undefined;
  const invalid = Boolean(error);
  const context = React.useMemo<FormFieldContextValue>(
    () => ({
      controlId,
      invalid,
      required,
      disabled,
      descriptionId,
      errorId,
      describedBy: [descriptionId, errorId].filter(Boolean).join(' ') || undefined,
    }),
    [controlId, invalid, required, disabled, descriptionId, errorId],
  );

  return (
    <FormFieldContext.Provider value={context}>
      <div
        className={cx(
          'haru-form-field',
          layout === 'row' && 'haru-form-field--row',
          className,
        )}
        data-invalid={invalid || undefined}
        data-disabled={disabled || undefined}
        style={style}
      >
        <div className="haru-form-field-text">
          <Label htmlFor={controlId} required={required} disabled={disabled}>
            {label}
          </Label>
          {description ? (
            <p id={descriptionId} className="haru-form-description">
              {description}
            </p>
          ) : null}
        </div>
        <div className="haru-form-field-control">
          {typeof children === 'function' ? children(context) : children}
        </div>
        {error ? (
          <p id={errorId} role="alert" className="haru-form-error">
            {error}
          </p>
        ) : null}
      </div>
    </FormFieldContext.Provider>
  );
}

export const FormDescription = React.forwardRef<
  HTMLParagraphElement,
  React.HTMLAttributes<HTMLParagraphElement>
>(({ className, ...props }, ref) => (
  <p ref={ref} className={cx('haru-form-description', className)} {...props} />
));
FormDescription.displayName = 'FormDescription';

export const FormMessage = React.forwardRef<
  HTMLParagraphElement,
  React.HTMLAttributes<HTMLParagraphElement>
>(({ className, ...props }, ref) => (
  <p ref={ref} role="alert" className={cx('haru-form-error', className)} {...props} />
));
FormMessage.displayName = 'FormMessage';

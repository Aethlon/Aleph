import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "../../../lib/utils";
import "./button.css";

/**
 * Button recipe. CVA names the variant/size combinations; `button.css` maps
 * them onto the theme tokens. `cn` (tailwind-merge) lets a caller's className
 * win over the recipe without hand-ordering strings.
 */
export const buttonVariants = cva("haru-btn", {
  variants: {
    variant: {
      default: "haru-btn--default",
      destructive: "haru-btn--destructive",
      outline: "haru-btn--outline",
      secondary: "haru-btn--secondary",
      ghost: "haru-btn--ghost",
      link: "haru-btn--link",
    },
    size: {
      default: "haru-btn--md",
      sm: "haru-btn--sm",
      lg: "haru-btn--lg",
      icon: "haru-btn--icon",
    },
  },
  defaultVariants: {
    variant: "default",
    size: "default",
  },
});

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, ...props }, ref) => (
    <button
      className={cn(buttonVariants({ variant, size }), className)}
      ref={ref}
      {...props}
    />
  )
);
Button.displayName = "Button";

export { Button };

import * as React from "react";
import { cn } from "@/lib/utils";

export interface InputProps extends React.InputHTMLAttributes<HTMLInputElement> {
  uiSize?: "default" | "sm";
}

const Input = React.forwardRef<HTMLInputElement, InputProps>(
  ({ className, type, uiSize = "default", ...props }, ref) => (
    <input
      type={type}
      ref={ref}
      className={cn(
        "flex w-full min-w-0 rounded-[6px] border border-line bg-raised text-fg placeholder:text-fg-muted transition-colors hover:border-line-strong focus-visible:outline-none focus-visible:border-brand-border focus-visible:ring-2 focus-visible:ring-brand-subtle disabled:cursor-not-allowed disabled:opacity-50",
        uiSize === "sm" ? "h-7 px-2 text-xs" : "h-8 px-2.5 text-[13px]",
        className,
      )}
      {...props}
    />
  ),
);
Input.displayName = "Input";

export { Input };

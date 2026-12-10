import * as React from "react";
import { Slot } from "@radix-ui/react-slot";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-[6px] font-medium transition-colors cursor-pointer select-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-45 [&_svg]:pointer-events-none [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default: "bg-brand text-fg-on-brand hover:bg-brand-hover",
        secondary:
          "border border-line bg-raised text-fg hover:border-line-strong hover:bg-overlay",
        outline:
          "border border-line bg-transparent text-fg hover:border-line-strong hover:bg-hover",
        ghost:
          "bg-transparent text-fg-secondary hover:bg-hover hover:text-fg",
        destructive:
          "bg-destructive text-destructive-foreground hover:brightness-110",
        selected:
          "border border-brand-border bg-selected text-fg hover:brightness-105",
      },
      size: {
        default: "h-8 px-3 text-[13px] [&_svg]:size-[15px]",
        sm: "h-7 px-2.5 text-xs [&_svg]:size-[13px]",
        xs: "h-6 px-2 text-[11px] [&_svg]:size-3",
        icon: "h-8 w-8 p-0 [&_svg]:size-[15px]",
        "icon-sm": "h-7 w-7 p-0 [&_svg]:size-3.5",
        "icon-xs": "h-6 w-6 p-0 [&_svg]:size-3",
      },
    },
    defaultVariants: {
      variant: "secondary",
      size: "sm",
    },
  },
);

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean;
}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, asChild = false, type, ...props }, ref) => {
    const Comp = asChild ? Slot : "button";
    return (
      <Comp
        ref={ref}
        type={asChild ? undefined : type ?? "button"}
        className={cn(buttonVariants({ variant, size, className }))}
        {...props}
      />
    );
  },
);
Button.displayName = "Button";

export { Button, buttonVariants };

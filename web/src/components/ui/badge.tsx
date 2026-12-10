import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const badgeVariants = cva(
  "inline-flex h-5 items-center gap-1 whitespace-nowrap rounded-[4px] px-1.5 text-[11px] font-medium ring-1 ring-inset [&_svg]:size-[11px] [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        neutral: "bg-raised text-fg-secondary ring-line",
        brand: "bg-brand-subtle text-brand-fg ring-brand-border",
        ok: "bg-[var(--brv-ok-subtle)] text-ok ring-[var(--brv-ok-border)]",
        warn: "bg-[var(--brv-warn-subtle)] text-warn ring-[var(--brv-warn-border)]",
        error: "bg-[var(--brv-error-subtle)] text-error ring-[var(--brv-error-border)]",
        info: "bg-[var(--brv-info-subtle)] text-info ring-[var(--brv-info-border)]",
        purple: "bg-[var(--brv-purple-subtle)] text-purple ring-[var(--brv-purple-border)]",
      },
    },
    defaultVariants: {
      variant: "neutral",
    },
  },
);

export interface BadgeProps
  extends React.HTMLAttributes<HTMLSpanElement>,
    VariantProps<typeof badgeVariants> {}

function Badge({ className, variant, ...props }: BadgeProps) {
  return <span className={cn(badgeVariants({ variant }), className)} {...props} />;
}

export { Badge, badgeVariants };

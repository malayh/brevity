import { Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ColumnSchema } from "@/lib/api";
import { cn } from "@/lib/utils";
import {
  isFilterGroup,
  type FilterCondition,
  type FilterGroup,
  type FilterNode,
  type FilterOp,
} from "./types";

const NONE = "__none__";

const OPS: Array<{ value: FilterOp; label: string; needsValue: boolean }> = [
  { value: "eq", label: "=", needsValue: true },
  { value: "neq", label: "!=", needsValue: true },
  { value: "contains", label: "contains", needsValue: true },
  { value: "not_contains", label: "not contains", needsValue: true },
  { value: "starts_with", label: "starts with", needsValue: true },
  { value: "ends_with", label: "ends with", needsValue: true },
  { value: "gt", label: ">", needsValue: true },
  { value: "gte", label: ">=", needsValue: true },
  { value: "lt", label: "<", needsValue: true },
  { value: "lte", label: "<=", needsValue: true },
  { value: "in", label: "in (a,b)", needsValue: true },
  { value: "not_in", label: "not in (a,b)", needsValue: true },
  { value: "is_null", label: "is null", needsValue: false },
  { value: "is_not_null", label: "is not null", needsValue: false },
];

export function countFilterConditions(group: FilterGroup | null | undefined): number {
  if (!group) return 0;
  let count = 0;
  for (const child of group.conditions) {
    if (isFilterGroup(child)) count += countFilterConditions(child);
    else count += 1;
  }
  return count;
}

export function cleanFilterGroup(group: FilterGroup | null | undefined): FilterGroup | null {
  if (!group) return null;
  const cleaned: FilterNode[] = [];
  for (const node of group.conditions) {
    if (isFilterGroup(node)) {
      const sub = cleanFilterGroup(node);
      if (sub && sub.conditions.length > 0) cleaned.push(sub);
    } else if (node.column) {
      if (node.op === "is_null" || node.op === "is_not_null") {
        cleaned.push({ column: node.column, op: node.op });
      } else if (node.op === "in" || node.op === "not_in") {
        const items = Array.isArray(node.value)
          ? node.value
          : String(node.value ?? "")
              .split(",")
              .map((s) => s.trim())
              .filter(Boolean);
        if (items.length > 0) cleaned.push({ column: node.column, op: node.op, value: items });
      } else if (node.value !== undefined && String(node.value) !== "") {
        cleaned.push({ column: node.column, op: node.op, value: node.value });
      }
    }
  }
  return cleaned.length > 0 ? { op: group.op, conditions: cleaned } : null;
}

export function FilterBuilder({
  columns,
  value,
  onChange,
  onClear,
}: {
  columns: ColumnSchema[];
  value: FilterGroup;
  onChange: (next: FilterGroup) => void;
  onClear: () => void;
}) {
  const firstCol = columns[0]?.name || "";

  return (
    <div className="flex flex-col gap-2 border-b border-line bg-surface px-3 py-2.5 text-xs sm:px-4">
      <GroupEditor
        group={value}
        columns={columns}
        firstCol={firstCol}
        depth={0}
        onChange={onChange}
        onClear={onClear}
      />
    </div>
  );
}

function GroupEditor({
  group,
  columns,
  firstCol,
  depth,
  onChange,
  onRemove,
  onClear,
}: {
  group: FilterGroup;
  columns: ColumnSchema[];
  firstCol: string;
  depth: number;
  onChange: (next: FilterGroup) => void;
  onRemove?: () => void;
  onClear?: () => void;
}) {
  const updateChild = (idx: number, nextNode: FilterNode) => {
    const next = [...group.conditions];
    next[idx] = nextNode;
    onChange({ ...group, conditions: next });
  };

  const removeChild = (idx: number) => {
    onChange({ ...group, conditions: group.conditions.filter((_, i) => i !== idx) });
  };

  const addCondition = () => {
    const cond: FilterCondition = { column: firstCol, op: "eq", value: "" };
    onChange({ ...group, conditions: [...group.conditions, cond] });
  };

  const addNestedGroup = () => {
    const nested: FilterGroup = {
      op: group.op === "and" ? "or" : "and",
      conditions: [{ column: firstCol, op: "eq", value: "" }],
    };
    onChange({ ...group, conditions: [...group.conditions, nested] });
  };

  return (
    <div
      className={cn(
        "flex flex-col gap-2",
        depth > 0 && "ml-2 rounded-[6px] border border-line bg-canvas p-2.5 sm:ml-4",
      )}
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
          {depth === 0 ? "Where" : "Group"}
        </span>
        <Select
          value={group.op}
          onValueChange={(v) => onChange({ ...group, op: v as "and" | "or" })}
        >
          <SelectTrigger uiSize="xs" className="w-[74px] font-mono font-semibold uppercase">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="and">AND</SelectItem>
            <SelectItem value="or">OR</SelectItem>
          </SelectContent>
        </Select>
        <Button variant="secondary" size="xs" onClick={addCondition}>
          <Plus />
          Condition
        </Button>
        {depth < 2 && (
          <Button variant="secondary" size="xs" onClick={addNestedGroup}>
            <Plus />
            {group.op === "and" ? "OR Group" : "AND Group"}
          </Button>
        )}
        {depth === 0 && onClear && (
          <Button variant="ghost" size="xs" onClick={onClear} className="ml-auto">
            Clear all
          </Button>
        )}
        {onRemove && (
          <Button
            variant="ghost"
            size="icon-xs"
            onClick={onRemove}
            className="ml-auto hover:text-error"
            title="Remove group"
          >
            <Trash2 />
          </Button>
        )}
      </div>

      {group.conditions.map((node, idx) =>
        isFilterGroup(node) ? (
          <GroupEditor
            key={idx}
            group={node}
            columns={columns}
            firstCol={firstCol}
            depth={depth + 1}
            onChange={(next) => updateChild(idx, next)}
            onRemove={() => removeChild(idx)}
          />
        ) : (
          <ConditionRow
            key={idx}
            condition={node}
            columns={columns}
            onChange={(next) => updateChild(idx, next)}
            onRemove={() => removeChild(idx)}
          />
        ),
      )}
    </div>
  );
}

function ConditionRow({
  condition,
  columns,
  onChange,
  onRemove,
}: {
  condition: FilterCondition;
  columns: ColumnSchema[];
  onChange: (next: FilterCondition) => void;
  onRemove: () => void;
}) {
  const opDef = OPS.find((o) => o.value === condition.op) ?? OPS[0];
  const colSchema = columns.find((c) => c.name === condition.column);
  const presetValues = colSchema?.enum_values ?? colSchema?.check_values ?? null;
  const displayVal = Array.isArray(condition.value)
    ? condition.value.join(", ")
    : String(condition.value ?? "");

  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <Select
        value={condition.column}
        onValueChange={(v) => onChange({ ...condition, column: v })}
      >
        <SelectTrigger uiSize="sm" className="w-full font-mono sm:w-40">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {columns.map((c) => (
            <SelectItem key={c.name} value={c.name} className="font-mono">
              {c.name}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>

      <Select
        value={condition.op}
        onValueChange={(v) => onChange({ ...condition, op: v as FilterOp })}
      >
        <SelectTrigger uiSize="sm" className="w-full sm:w-32">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {OPS.map((o) => (
            <SelectItem key={o.value} value={o.value}>
              {o.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>

      {opDef.needsValue &&
        (presetValues && (condition.op === "eq" || condition.op === "neq") ? (
          <Select
            value={displayVal || NONE}
            onValueChange={(v) => onChange({ ...condition, value: v === NONE ? "" : v })}
          >
            <SelectTrigger uiSize="sm" className="w-full sm:w-40">
              <SelectValue placeholder="Select value..." />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={NONE}>Select value...</SelectItem>
              {presetValues.map((v) => (
                <SelectItem key={v} value={v}>
                  {v}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        ) : (
          <Input
            uiSize="sm"
            value={displayVal}
            onChange={(e) => onChange({ ...condition, value: e.target.value })}
            placeholder={condition.op === "in" || condition.op === "not_in" ? "val1, val2" : "Value..."}
            className="min-w-0 flex-1 font-mono sm:w-44 sm:flex-none"
          />
        ))}

      <Button
        variant="ghost"
        size="icon-sm"
        onClick={onRemove}
        className="hover:text-error"
        title="Remove condition"
      >
        <Trash2 />
      </Button>
    </div>
  );
}

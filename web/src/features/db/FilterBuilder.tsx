import { Plus, Trash2 } from "lucide-react";
import type { ColumnSchema } from "../../lib/api";
import {
  isFilterGroup,
  type FilterCondition,
  type FilterGroup,
  type FilterNode,
  type FilterOp,
} from "./types";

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
    <div className="flex flex-col gap-2 border-b border-line bg-surface px-4 py-2.5 text-xs">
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
      className={`flex flex-col gap-2 ${
        depth > 0 ? "ml-4 rounded-md border border-line bg-canvas p-2.5" : ""
      }`}
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-[11px] font-semibold uppercase tracking-wide text-fg-muted">
          {depth === 0 ? "Where" : "Group"}
        </span>
        <select
          value={group.op}
          onChange={(e) => onChange({ ...group, op: e.target.value as "and" | "or" })}
          className="h-6 rounded border border-line bg-raised px-1.5 font-mono text-[11px] font-semibold uppercase"
        >
          <option value="and">AND</option>
          <option value="or">OR</option>
        </select>
        <button
          type="button"
          onClick={addCondition}
          className="inline-flex h-6 items-center gap-1 rounded border border-line bg-raised px-2 text-[11px] hover:border-line-strong cursor-pointer"
        >
          <Plus className="h-3 w-3" />
          Condition
        </button>
        {depth < 2 && (
          <button
            type="button"
            onClick={addNestedGroup}
            className="inline-flex h-6 items-center gap-1 rounded border border-line bg-raised px-2 text-[11px] hover:border-line-strong cursor-pointer"
          >
            <Plus className="h-3 w-3" />
            {group.op === "and" ? "OR Group" : "AND Group"}
          </button>
        )}
        {depth === 0 && onClear && (
          <button
            type="button"
            onClick={onClear}
            className="ml-auto text-[11px] text-fg-muted hover:text-fg cursor-pointer"
          >
            Clear all
          </button>
        )}
        {onRemove && (
          <button
            type="button"
            onClick={onRemove}
            className="ml-auto text-fg-muted hover:text-[var(--brv-error)] cursor-pointer"
            title="Remove group"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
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
      <select
        value={condition.column}
        onChange={(e) => onChange({ ...condition, column: e.target.value })}
        className="h-7 rounded border border-line bg-raised px-2 font-mono text-xs"
      >
        {columns.map((c) => (
          <option key={c.name} value={c.name}>
            {c.name}
          </option>
        ))}
      </select>

      <select
        value={condition.op}
        onChange={(e) => onChange({ ...condition, op: e.target.value as FilterOp })}
        className="h-7 rounded border border-line bg-raised px-2 text-xs"
      >
        {OPS.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>

      {opDef.needsValue &&
        (presetValues && (condition.op === "eq" || condition.op === "neq") ? (
          <select
            value={displayVal}
            onChange={(e) => onChange({ ...condition, value: e.target.value })}
            className="h-7 min-w-36 rounded border border-line bg-raised px-2 text-xs"
          >
            <option value="">Select value...</option>
            {presetValues.map((v) => (
              <option key={v} value={v}>
                {v}
              </option>
            ))}
          </select>
        ) : (
          <input
            value={displayVal}
            onChange={(e) => onChange({ ...condition, value: e.target.value })}
            placeholder={condition.op === "in" || condition.op === "not_in" ? "val1, val2" : "Value..."}
            className="h-7 min-w-40 rounded border border-line bg-raised px-2 font-mono text-xs outline-none focus:border-brand-border"
          />
        ))}

      <button
        type="button"
        onClick={onRemove}
        className="inline-flex h-7 w-7 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-[var(--brv-error)] cursor-pointer"
        title="Remove condition"
      >
        <Trash2 className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

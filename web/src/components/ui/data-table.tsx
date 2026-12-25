import { ArrowDownIcon, ArrowUpIcon } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { Loading } from "@/components/ui/spinner"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"

export interface Column<Row> {
  id: string
  header: string
  cell: (row: Row) => ReactNode
  /** Makes the column sortable. */
  sortValue?: (row: Row) => string | number
}

type Sort = { id: string; descending: boolean }

/** A table with sorting, loading, and empty states. Scrolls sideways on phones. */
export function DataTable<Row>({
  label,
  columns,
  rows,
  rowKey,
  loading = false,
  empty,
  defaultSort,
}: {
  /** Names the table for screen readers. */
  label: string
  columns: Column<Row>[]
  rows: Row[]
  rowKey: (row: Row) => string
  loading?: boolean
  empty: ReactNode
  defaultSort?: Sort
}) {
  const [sort, setSort] = useState(defaultSort)
  const sorted = useMemo(() => {
    const value = columns.find((column) => column.id === sort?.id)?.sortValue
    if (!sort || !value) return rows
    const direction = sort.descending ? -1 : 1
    return [...rows].sort((a, b) => {
      const x = value(a)
      const y = value(b)
      return direction * (typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y)))
    })
  }, [rows, columns, sort])

  if (loading) return <Loading />
  if (!rows.length) return <>{empty}</>

  return (
    <div className="rounded-lg border bg-panel">
      <Table aria-label={label}>
        <TableHeader>
          <TableRow>
            {columns.map((column) => {
              const active = sort?.id === column.id ? sort : undefined
              const Arrow = active?.descending ? ArrowDownIcon : ArrowUpIcon
              return (
                <TableHead
                  key={column.id}
                  aria-sort={active ? (active.descending ? "descending" : "ascending") : undefined}
                >
                  {column.sortValue ? (
                    <button
                      type="button"
                      className="inline-flex h-6 items-center gap-1 rounded-sm font-medium hover:text-foreground"
                      onClick={() => setSort({ id: column.id, descending: active ? !active.descending : false })}
                    >
                      {column.header}
                      {active && <Arrow aria-hidden className="size-3.5" />}
                    </button>
                  ) : (
                    column.header
                  )}
                </TableHead>
              )
            })}
          </TableRow>
        </TableHeader>
        <TableBody>
          {sorted.map((row) => (
            <TableRow key={rowKey(row)}>
              {columns.map((column) => (
                <TableCell key={column.id} className="tabular-nums">
                  {column.cell(row)}
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </div>
  )
}

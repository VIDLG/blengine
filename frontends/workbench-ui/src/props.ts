import type { ReactNode } from 'react'
export interface ActionProps {
  title: string
  onPress: () => void
  disabled?: boolean
  'data-testid'?: string
  accessibilityLabel?: string
  selected?: boolean
  compact?: boolean
}

export interface RowProps {
  children: ReactNode
  'data-testid'?: string
  compact?: boolean
}

export interface StatusProps {
  children: string
  'data-testid'?: string | undefined
  error?: boolean
  live?: boolean
}

interface Reading {
  value: string
  id?: string
}

export interface ScanOverviewProps {
  phase: Reading
  resultCount: number
  link?: Reading
  gatt?: Reading
  notifications?: Reading
}

export type DeviceListProps = {
  'data-testid'?: string
  samples: readonly string[]
} | {
  'data-testid'?: string
  devices: readonly {
    key: string
    name: string | null | undefined
    rssi: number | null | undefined
    details?: string
    connectLabel?: string
    onConnect: () => void
    disabled?: boolean
  }[]
}

export interface GattDetailsProps {
  'data-testid'?: string
  topology?: { services: number; characteristics: number; omitted: number } | null
  summaryId?: string
  rows: readonly string[]
  rowsId?: string
  value?: string | undefined
  children?: ReactNode
}

export interface NotificationHistoryProps {
  mode: string | undefined
  total: number
  samples: readonly string[]
  error: string | undefined
  ids: { panel: string; mode: string; count: string; samples: string; error: string }
  children?: ReactNode
}

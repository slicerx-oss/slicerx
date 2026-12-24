// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Setting values as a model writes them, read into the project's values.
import { settingDef } from '@slicerx/settings'
import type { KbSetting } from './kb'

/**
 * Models often write percents and numbers as strings ("25%", "0.2"): they become numbers. A percent for a setting that
 * takes an amount or a percent stays as written, since the plain number is an amount there: a seam gap of 10 is 10 mm.
 */
export function writtenValue<T>(key: string, raw: T): T | number | string {
  if (typeof raw !== 'string') return raw
  const text = raw.trim()
  if (!/^-?\d+(\.\d+)?%?$/.test(text)) return raw
  const type = settingDef(key)?.type
  return text.endsWith('%') && (type === 'floatOrPercent' || type === 'floatsOrPercents') ? text : Number.parseFloat(text)
}

/** The number a value's bounds hold it to: a percent width as its share of the nozzle, in mm. */
export function boundedNumber(def: KbSetting, v: unknown, nozzle: number): number | undefined {
  if (typeof v === 'number') return v
  if (def.type !== 'percent_or_mm' || typeof v !== 'string' || !v.endsWith('%')) return undefined
  return Number(((Number.parseFloat(v) * nozzle) / 100).toFixed(3))
}

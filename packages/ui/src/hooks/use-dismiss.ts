'use client'
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { useEffect, useLayoutEffect, useRef, type RefObject } from 'react'

/**
 * Calls onDismiss on Escape or on a pointer down outside the element, while active. A press on the button that opened
 * it, in the same MenuAnchor, is left to that button's click: closed on the press, the click would open it again.
 */
export function useDismiss(ref: RefObject<HTMLElement | null>, active: boolean, onDismiss: () => void): void {
  const anchor = useRef<Element | null>(null)
  // read before the element is lifted out of its anchor into a portal
  useLayoutEffect(() => {
    anchor.current = active ? (ref.current?.closest('.sx-menu-anchor') ?? null) : null
  }, [ref, active])
  useEffect(() => {
    if (!active) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation()
        // the browser would also close the dialog it is in
        e.preventDefault()
        onDismiss()
      }
    }
    const onDown = (e: PointerEvent) => {
      const el = ref.current
      if (!el || !(e.target instanceof Node) || el.contains(e.target)) return
      const opener = e.target instanceof Element ? e.target.closest('[aria-haspopup][aria-expanded="true"]') : null
      if (!opener || !anchor.current?.contains(opener)) onDismiss()
    }
    document.addEventListener('keydown', onKey)
    document.addEventListener('pointerdown', onDown)
    return () => {
      document.removeEventListener('keydown', onKey)
      document.removeEventListener('pointerdown', onDown)
    }
  }, [ref, active, onDismiss])
}

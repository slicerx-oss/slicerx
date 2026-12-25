// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A live camera session's picture. Most sessions publish a MediaStream, which plays in a <video>. In the
// Linux web view the session hands over the canvas its frames are drawn on, and that canvas is shown itself.
import { useEffect, useLayoutEffect, useRef } from 'react'
import type { CameraSession } from './stream'

export function LivePicture({ session, className, held, label }: { session: Pick<CameraSession, 'media' | 'canvas'> | null; className: string; /** kept invisible under the first look cover */ held?: boolean | undefined; label: string }) {
  const video = useRef<HTMLVideoElement>(null)
  const box = useRef<HTMLDivElement>(null)
  const canvas = session?.canvas
  useEffect(() => {
    if (video.current) video.current.srcObject = session?.media ?? null
  }, [session])
  useLayoutEffect(() => {
    if (!canvas) return
    box.current?.append(canvas)
    return () => canvas.remove()
  }, [canvas])
  useLayoutEffect(() => {
    if (!canvas) return
    canvas.className = className
    canvas.setAttribute('role', 'img')
    canvas.setAttribute('aria-label', label)
    canvas.toggleAttribute('data-held', Boolean(held))
  }, [canvas, className, held, label])
  // The box has no layout of its own, so the canvas sits where the <video> would.
  if (canvas) return <div ref={box} style={{ display: 'contents' }} />
  return <video ref={video} className={className} data-held={held} autoPlay muted playsInline aria-label={label} />
}

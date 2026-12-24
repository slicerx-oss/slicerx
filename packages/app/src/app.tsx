// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { AppFeature, Host } from '@slicerx/contracts'
import { assistantBrand, onAssistantBrand } from '@slicerx/contracts'
import type { EditionConfig } from '@slicerx/edition-config'
import { AppTooltips } from './lib/tip-host'
import { ProfileFollow } from './shell/profile-follow'
import { Frame, keepPressedControlsInPlace, keymapFor, setMotionPreference, ThemeProvider, ToastProvider, type Theme } from '@slicerx/ui'
import { applyType, DEFAULT_THEMES, themeForScheme, themeFromFile } from '@slicerx/ui/theme'
import '@slicerx/ui/styles.css'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react'
import { toggleRail } from './shell/edge-keys'
import { registerCommands, registerCommandsLater, runCommand } from './commands/registry'
import { useNativeMenu } from './commands/use-native-menu'
import { EditionContext, editionTheme, NEUTRAL, setCurrentEdition, useEdition } from './edition'
import { editionLogo } from './shell/edition-logo'
import { FeaturesContext, resolveFeatures, useFeatures } from './features'
import { HostContext, useHost } from './host'
import { inTextField, matchShortcut } from './lib/keys'
import { lookCommandFor, onControl } from './controls/global-keys'
import { LazySlot, WorkspaceBoundary } from './shell/boundary'
import { CommandBarSlot } from './shell/command-bar-slot'
import { commandBarMayOpen, modalShowing } from './shell/command-draft'
import { ASSISTANT_NAME } from '@slicerx/pilot/name'
import { bridgeConnector } from './link/connector'
import { Status, ToastBridge } from './shell/overlays'
import { TopBar } from './shell/top-bar'
import { PhoneTabs } from './shell/phone-tabs'
import { loadApprovalDialog } from './shell/approval-load'
import { orderWorkspaces, setupCommands, useApplyLook, useLayout, useLookChoice } from './first-run/look'
import { useAskForPrinter } from './first-run/ask-printer'
import { isDirty, startDirtyTracking } from './project/unsaved'
import { noteWorkspaceUp, startChunkReload } from './lib/chunk-reload'
import { useFolderThemes } from './theme/folder'
import { get, pilotState, pushRecent, set, setModelMode, showsLayers, toast, useApp } from './state/store'
import { startSpaceMouseWhenOn } from './viewport/spacemouse-loader'
import { hostSlices, mimirOn, setHostSlices, setMimirOn, stayInModel, useCadShown, useModelMode } from './state/model-mode'
import { setOffered } from './state/offered'
import { startAutoSliceLoaded } from './state/auto-slice-load'
import { updaterRegistered } from './updates/hold'
import { toolStore } from './plate/tools'
import { startReadySignal } from './lib/ready-signal'
import { usePhoneRoot } from './lib/phone-layout'
import { nativeCrashHost, startCrashCapture } from './bugs/crash'
import { needsAgreement } from './first-run/agreement-check'
import { onboardingRerun } from './first-run/onboarding'
import { hasLegacySetupPrinters, withHandPrinters } from './lib/hand-printers'
import './styles/fonts'
import { Loading } from './shell/loading'
import './styles/app.css'

const DeferredEffects = lazy(() => import('./shell/deferred-effects').then((m) => ({ default: m.DeferredEffects })))
const ApprovalDialog = lazy(() => loadApprovalDialog().then((m) => ({ default: m.ApprovalDialog })))
const CalibrationDialog = lazy(() => import('./calibration/dialog').then((m) => ({ default: m.CalibrationDialog })))
const UnsavedDialog = lazy(() => import('./project/unsaved-dialog').then((m) => ({ default: m.UnsavedDialog })))
const MultiBodyDialog = lazy(() => import('./plate/multi-body-dialog').then((m) => ({ default: m.MultiBodyDialog })))
const ProjectGcodeDialog = lazy(() => import('./project/gcode-dialog').then((m) => ({ default: m.ProjectGcodeDialog })))
const ProjectOpenDialog = lazy(() => import('./project/open-dialog').then((m) => ({ default: m.ProjectOpenDialog })))
const ProjectsDialog = lazy(() => import('./project/projects-dialog').then((m) => ({ default: m.ProjectsDialog })))
const CameraPlayer = lazy(() => import('./camera/player').then((m) => ({ default: m.CameraPlayer })))
const Studio = lazy(() => import('./workspaces/studio').then((m) => ({ default: m.Studio })))
// The plate's fit check, wherever the person is (plate/fit-check.ts); its code stays out of the shell.
const FitWatch = lazy(() => import('./plate/fit-check').then((m) => ({ default: m.FitWatch })))
const Library = lazy(() => import('./workspaces/library/library').then((m) => ({ default: m.Library })))
// Not part of first paint: each loads the first time it opens. The command bar stays eager so the first keystroke after Cmd+K lands.
const AppLinkPrompt = lazy(() => import('./app-link/prompt').then((m) => ({ default: m.AppLinkPrompt })))
const SettingsDialog = lazy(() => import('./shell/settings').then((m) => ({ default: m.SettingsDialog })))
const PrintSheet = lazy(() => import('./send/print-sheet').then((m) => ({ default: m.PrintSheet })))
const AboutDialog = lazy(() => import('./shell/about').then((m) => ({ default: m.AboutDialog })))
const ShortcutsDialog = lazy(() => import('./shell/about').then((m) => ({ default: m.ShortcutsDialog })))
const FirstRun = lazy(() => import('./first-run/first-run').then((m) => ({ default: m.FirstRun })))
const ChecksDialog = lazy(() => import('./plate/checks-dialog').then((m) => ({ default: m.ChecksDialog })))
const RepairDialog = lazy(() => import('./plate/repair-dialog').then((m) => ({ default: m.RepairDialog })))
const SvgImportDialog = lazy(() => import('./cad/svg-dialog').then((m) => ({ default: m.SvgImportDialog })))
const ResumeDialog = lazy(() => import('./plate/resume-dialog').then((m) => ({ default: m.ResumeDialog })))
const Agreement = lazy(() => import('./first-run/agreement').then((m) => ({ default: m.Agreement })))
const BugReportDialog = lazy(() => import('./bugs/report-dialog').then((m) => ({ default: m.BugReportDialog })))
// In-app updates load only where the desktop shell registered an updater.
const UpdatesRoot = lazy(() => import('./updates/root').then((m) => ({ default: m.UpdatesRoot })))

/**
 * The whole app. `theme` rebrands it (colors, fonts, radii); without one the user's light or dark choice
 * applies. `logo` fills the app bar's logo slot; without one an edition other than SlicerX shows its own
 * (brand.logo in its config).
 */
export function SlicerXApp({ host, features = [], theme, edition = NEUTRAL, logo }: { host: Host; features?: readonly AppFeature[]; theme?: Theme; edition?: EditionConfig; logo?: ReactNode }) {
  // Text outside React (toasts, errors, menus) names the app through appName(); set before anything renders.
  setCurrentEdition(edition)
  useSyncExternalStore(onAssistantBrand, assistantBrand, assistantBrand)
  // A host that cannot slice (the CAD-only browser build) keeps the app in Model; set before anything renders.
  setHostSlices(host.capabilities.slicing !== false)
  const brandLogo = useMemo(() => logo ?? editionLogo(edition), [logo, edition])
  const scheme = useApp((s) => s.scheme)
  const themeIds = useApp((s) => s.themeIds)
  const userThemes = useApp((s) => s.userThemes)
  const folderThemes = useApp((s) => s.folderThemes)
  const themeCache = useApp((s) => s.themeCache)
  const fonts = useApp((s) => s.fonts)
  const contrast = useApp((s) => s.appearance.contrast)
  const colorVision = useApp((s) => s.appearance.colorVision)
  const textSize = useApp((s) => s.appearance.textSize)
  const fontWeight = useApp((s) => s.appearance.fontWeight)
  const chosen = useMemo(() => themeFromFile(themeForScheme(scheme, themeIds, [...themeCache, ...userThemes, ...folderThemes]), fonts, { contrast, colorVision }), [scheme, themeIds, themeCache, userThemes, folderThemes, fonts, contrast, colorVision])
  // A chosen bundled theme the app has no file for yet (a profile from before the cache) loads once from the theme bundle.
  useEffect(() => {
    const have = new Set([...DEFAULT_THEMES, ...themeCache, ...userThemes, ...folderThemes].map((t) => t.id))
    if (have.has(themeIds.dark) && have.has(themeIds.light)) return
    void import('./theme/cache').then((m) => m.cacheThemes(themeIds))
  }, [themeIds, themeCache, userThemes, folderThemes])
  // The 3D mouse follows its setting from the start, whatever tab opens first. Its driver (viewport/spacemouse.ts)
  // loads only once the setting is on, then follows the setting itself.
  useEffect(() => startSpaceMouseWhenOn(), [])
  const active = theme ?? editionTheme(edition, scheme, chosen)
  const [client] = useState(() => new QueryClient({ defaultOptions: { queries: { retry: 1, refetchOnWindowFocus: false } } }))
  // The assistant off means off everywhere: no commands, no mimir tab. Not yet connected keeps both, and the tab answers with scripted replies.
  const pilotEnabled = useApp((s) => pilotState(s) !== 'off')
  const featureSet = useMemo(() => resolveFeatures(host, pilotEnabled ? features : features.filter((f) => f.id !== 'pilot')), [host, features, pilotEnabled])
  // the mimir tab follows: right for the first frame, and again whenever mimir is turned on or off
  const assistantOn = featureSet.ids.has('pilot')
  useState(() => setMimirOn(assistantOn))
  useLayoutEffect(() => setMimirOn(assistantOn), [assistantOn])
  // A pre-alpha build asks for the agreement before anything else, and catches crashes from the first frame.
  useState(() => {
    // before the first frame, so the tab bar never shifts as it loads
    if (host.build.dev) set({ devBuild: true })
    if (needsAgreement(edition, host, get().agreement)) set({ agreementOpen: true })
    // A release that changed onboarding opens setup again: all of it, prefilled, before beta; only the new steps after.
    const rerun = get().setup ? null : onboardingRerun(edition.release.stage, get().firstRun)
    if (rerun) set({ setup: { step: 'welcome', rerun: true, ...rerun } })
  })
  // Printers added by hand join the host's printers; setup's old list moves into the store once.
  useState(() => {
    if (host.printers) host.printers = withHandPrinters(host.printers)
    if (hasLegacySetupPrinters()) void import('./first-run/setup-host').then((m) => m.migrateSetupPrinters())
  })
  // mimir's memory for this edition, and the account its notes sync with, from the start: the app link's
  // mimir.memory answers before the mimir tab or Settings > Memory ever mounts. Loads after the first frame.
  useEffect(() => {
    let live = true
    void import('./pilot-connect/memory').then((m) => {
      if (live) m.startAppMemory(host, edition)
    })
    return () => {
      live = false
    }
  }, [host, edition])
  // Crashes are caught from the start; the report code loads after the first frame and takes the early ones.
  useEffect(() => startCrashCapture(), [])
  useEffect(() => {
    let stop: (() => void) | null = null
    let gone = false
    void import('./bugs/reports').then((m) => {
      if (!gone) stop = m.startBugReports(host, edition)
    })
    return () => {
      gone = true
      stop?.()
    }
  }, [host, edition])
  // Settings > Appearance > Motion, else the edition's default, on the root before paint (ui motion.ts)
  const motion = useApp((s) => s.motion) ?? edition.firstRun.defaultMotion ?? 'full'
  useLayoutEffect(() => setMotionPreference(motion), [motion])
  // Settings > Look and feel > Text size and Font weight move the type tokens on the root
  useLayoutEffect(() => applyType(textSize, fontWeight), [textSize, fontWeight])
  return (
    <HostContext value={host}>
      <EditionContext value={edition}>
      <FeaturesContext value={featureSet}>
        <QueryClientProvider client={client}>
          <ThemeProvider theme={active} logo={brandLogo}>
            <LazySlot><DeferredEffects /></LazySlot>
            <ToastProvider>
              <Shell />
              <ToastBridge />
            </ToastProvider>
          </ThemeProvider>
        </QueryClientProvider>
      </FeaturesContext>
      </EditionContext>
    </HostContext>
  )
}

/** Launch's printer setup ask, in a leaf of its own: the bridge, setup and fleet state it reads never render the shell. */
function AskForPrinter() {
  useAskForPrinter()
  return null
}

function Shell() {
  const host = useHost()
  const approval = useApp((s) => s.approval)
  const assistant = useSyncExternalStore(onAssistantBrand, assistantBrand, assistantBrand)
  // Anything that asks for Slice (a key, a link, a saved pref) lands back in Model when the host cannot slice.
  useEffect(() => (hostSlices() ? undefined : stayInModel()), [])
  // Background slicing after edits (Settings > Auto slice), its code loaded outside the shell's startup code.
  useEffect(() => (hostSlices() ? startAutoSliceLoaded(host) : undefined), [host])
  // heimdall's plate check after edits to a by-object plate, where the host has one (the desktop). It loads with the
  // app but outside the shell's startup code, as the footprint rule it uses does (apps/web bundle-size budget).
  useEffect(() => {
    if (!hostSlices()) return undefined
    let stop: (() => void) | undefined
    let gone = false
    void import('./plate/engine-check').then((m) => {
      if (!gone) stop = m.startEngineCheck(host)
    })
    return () => {
      gone = true
      stop?.()
    }
  }, [host])
  // Arrange in the engine, where the host has it (the desktop): the same call and layout as sx and the MCP server.
  useEffect(() => {
    if (!hostSlices() || !host.slicer.arrangePlate) return undefined
    let stop: (() => void) | undefined
    let gone = false
    void import('./plate/engine-arrange').then((m) => {
      if (!gone) stop = m.setArrangeEngine(host.slicer)
    })
    return () => {
      gone = true
      stop?.()
    }
  }, [host])
  // The page says when it is ready, so scripts wait on that and not on a fixed time.
  useEffect(() => startReadySignal(), [])
  // Code that failed to download (a dropped connection while the app starts) is fetched again by a reload.
  useEffect(() => startChunkReload(), [])
  // Closing the tab with unsaved changes asks first. The desktop app asks through confirmDiscard.
  useEffect(() => {
    startDirtyTracking()
    const ask = (e: BeforeUnloadEvent) => {
      if (!isDirty()) return
      e.preventDefault()
      e.returnValue = ''
    }
    window.addEventListener('beforeunload', ask)
    return () => window.removeEventListener('beforeunload', ask)
  }, [])
  // Work that was never saved is autosaved a few seconds after each change and offered back at the next start.
  useEffect(() => {
    let stop = () => {}
    let stopOffer = () => {}
    let gone = false
    void import('./project/autosave').then((m) => {
      if (gone) return
      stop = m.startAutosave()
      void m.findRecovery().then(async (r) => {
        // After the desktop shell reloaded a window whose view stopped, the work comes back without asking.
        const crash = (await nativeCrashHost()?.recovery?.().catch(() => null)) ?? null
        if (gone) return
        if (crash) {
          void import('./project/view-crash').then((v) =>
            v.recoverAfterViewCrash(host, crash, r, undefined, (s) => {
              if (gone) s()
              else stopOffer = s
            }),
          )
        } else if (r && m.nothingToLose()) stopOffer = m.offerRecovery()
      })
    })
    return () => {
      gone = true
      stop()
      stopOffer()
    }
  }, [host])
  const projectsOpen = useApp((s) => s.projectsDialog !== null)
  const unsavedOpen = useApp((s) => s.unsavedPrompt !== null)
  const multiBodyOpen = useApp((s) => s.multiBodyPrompt !== null)
  // A model file of several bodies asks how to load them while the app shows. Loaded after first paint, with the import.
  useEffect(() => {
    let off: (() => void) | undefined
    let gone = false
    void import('./state/multi-body').then((m) => {
      if (!gone) off = m.enableMultiBodyPrompt()
    })
    return () => {
      gone = true
      off?.()
    }
  }, [])
  const projectGcodeOpen = useApp((s) => s.projectGcode?.asking === true)
  const projectOpenAsk = useApp((s) => s.projectOpenAsk !== null)
  const settingsOpen = useApp((s) => s.settingsOpen)
  const bridgeOn = useApp((s) => s.bridgeStatus.state === 'on')
  const printSheetOpen = useApp((s) => s.printSheet !== null)
  const aboutOpen = useApp((s) => s.aboutOpen)
  const shortcutsOpen = useApp((s) => s.shortcutsOpen)
  const { features, workspaces: available, settings: featureSettings } = useFeatures()
  const layout = useLayout()
  const workspaces = useMemo(() => orderWorkspaces(available, layout), [available, layout])
  const setup = useApp((s) => s.setup)
  const agreementOpen = useApp((s) => s.agreementOpen)
  const bugReportOpen = useApp((s) => s.bugReportOpen)
  // Setup and the agreement cover the whole window; the workspace (and its viewport) starts once they close.
  const covered = (setup !== null || agreementOpen) && host.kind !== 'embedded'
  const calibrationOpen = useApp((s) => s.calibrationOpen)
  const cameraOpen = useApp((s) => s.cameraPlayer !== null)
  const stored = useApp((s) => s.workspace)
  const current = workspaces.find((w) => w.id === stored) ?? workspaces[0]
  const workspace = current?.id ?? 'prepare'
  // a crash names the tab the person is on: the plate workspace shows as Model or mimir as well as Slice
  const mode = useModelMode()
  const cad = useCadShown()
  const shownName = workspace === 'prepare' && mode === 'mimir' ? ASSISTANT_NAME : workspace === 'prepare' && cad && mode !== 'slice' ? 'Model' : (current?.label ?? 'This workspace')

  // The built-in commands load right after first paint; a command run before they land waits for them.
  useEffect(() => registerCommandsLater(() => import('./commands/builtin').then((m) => m.builtinCommands(host, workspaces))), [host, workspaces, assistant.name])
  useEffect(() => registerCommands(features.flatMap((f) => f.commands?.(host) ?? [])), [host, features, assistant.name])
  useEffect(() => registerCommands(setupCommands()), [])
  // The desktop app starts its own bridge and connects to it without asking.
  useEffect(() => {
    if (bridgeConnector()?.automatic) void import('./link/bridge').then((m) => m.connectBridge(host))
  }, [host])
  // Presets in use come back at startup; the preset code loads only when there is one.
  useEffect(() => {
    if (Object.keys(get().activePresets).length) void import('./presets/presets').then((m) => m.restorePresets()).catch(() => undefined)
  }, [])
  useApplyLook()
  useFolderThemes(host)
  useGlobalKeys(workspaces.map((w) => w.id))
  useNativeMenu()
  useFileDrops()
  usePhoneRoot()

  useEffect(() => {
    if (stored !== workspace) set({ workspace })
  }, [stored, workspace])
  // The app link names and checks workspaces and Settings sections by what the window offers.
  useEffect(() => setOffered({ workspaces, settings: featureSettings }), [workspaces, featureSettings])

  const edition = useEdition()
  useEffect(() => {
    document.title = edition.brand.name
  }, [edition])

  useEffect(() => {
    performance.mark('sx-interactive')
  }, [])
  // A pressed radio, tab, switch, checkbox, select or section header never moves: what it changes settles around it.
  useEffect(() => keepPressedControlsInPlace(), [])

  // Setup or the agreement covers the workspace: no workspace will say a download failed, so the toast does.
  useEffect(() => {
    if (covered) noteWorkspaceUp()
  }, [covered])

  const Feature = current?.component ?? null
  return (
    <>
      <Frame
        bar={<TopBar />}
        status={
          <>
            <Status />
            <PhoneTabs />
          </>
        }
        className="app" data-workspace={workspace}>
        <WorkspaceBoundary name={shownName}>
          {covered ? null : (
            <Suspense fallback={<Loading />}>
              {workspace === 'prepare' ? <Studio /> : null}
              {workspace === 'library' ? <Library /> : null}
              {Feature ? <Feature /> : null}
              <WorkspaceUp />
            </Suspense>
          )}
        </WorkspaceBoundary>
      </Frame>
      <CommandBarSlot />
      <LazySlot>
        <ResumeDialog />
      </LazySlot>
      <LazySlot>
        <RepairDialog />
      </LazySlot>
      <LazySlot>
        <ChecksDialog />
      </LazySlot>
      <LazySlot>
        <SvgImportDialog />
      </LazySlot>
      {printSheetOpen ? (
        <LazySlot>
          <PrintSheet />
        </LazySlot>
      ) : null}
      {approval && <LazySlot><ApprovalDialog /></LazySlot>}
      {bridgeOn ? (
        <LazySlot>
          <AppLinkPrompt />
        </LazySlot>
      ) : null}
      {settingsOpen ? (
        <LazySlot>
          <SettingsDialog />
        </LazySlot>
      ) : null}
      <AppTooltips />
      <ProfileFollow />
      <AskForPrinter />
      <LazySlot>
        <FitWatch />
      </LazySlot>
      {aboutOpen ? (
        <LazySlot>
          <AboutDialog />
        </LazySlot>
      ) : null}
      {shortcutsOpen ? (
        <LazySlot>
          <ShortcutsDialog />
        </LazySlot>
      ) : null}
      {cameraOpen ? (
        <LazySlot>
          <CameraPlayer />
        </LazySlot>
      ) : null}
      {updaterRegistered() ? (
        <LazySlot>
          <UpdatesRoot />
        </LazySlot>
      ) : null}
      {unsavedOpen ? (
        <LazySlot>
          <UnsavedDialog />
        </LazySlot>
      ) : null}
      {multiBodyOpen ? (
        <LazySlot>
          <MultiBodyDialog />
        </LazySlot>
      ) : null}
      {projectGcodeOpen ? (
        <LazySlot>
          <ProjectGcodeDialog />
        </LazySlot>
      ) : null}
      {projectOpenAsk ? (
        <LazySlot>
          <ProjectOpenDialog />
        </LazySlot>
      ) : null}
      {projectsOpen ? (
        <LazySlot>
          <ProjectsDialog />
        </LazySlot>
      ) : null}
      {calibrationOpen ? (
        <LazySlot>
          <CalibrationDialog />
        </LazySlot>
      ) : null}
      {bugReportOpen ? (
        <LazySlot>
          <BugReportDialog />
        </LazySlot>
      ) : null}
      {agreementOpen && host.kind !== 'embedded' ? (
        <Suspense fallback={<div className="fr-loading" aria-busy="true" />}>
          <Agreement />
        </Suspense>
      ) : setup && host.kind !== 'embedded' ? (
        <Suspense fallback={<div className="fr-loading" aria-busy="true" />}>
          <FirstRun />
        </Suspense>
      ) : null}
    </>
  )
}

function runShortcut(id: string): void {
  // The built-in commands may still be loading, so a shortcut asks the registry rather than looking first.
  void runCommand(id).then((r) => {
    if (r.ok || r.reason !== 'unknown') pushRecent(id)
    if (!r.ok && r.reason !== 'unknown') toast(r.message)
  })
}

/** The app's shortcuts, wherever the focus is. Exported for its test. */
export function useGlobalKeys(order: readonly string[]): void {
  const key = order.join(',')
  const choice = useLookChoice()
  const choiceRef = useRef(choice)
  choiceRef.current = choice
  useEffect(() => {
    const ids = key.split(',')
    const onKey = (e: KeyboardEvent) => {
      // Nothing runs behind the agreement.
      if (get().agreementOpen) return
      if (matchShortcut(e, 'Mod+K')) {
        e.preventDefault()
        if (!get().commandOpen && !commandBarMayOpen()) return
        set((s) => ({ commandOpen: !s.commandOpen }))
        return
      }
      const s = get()
      if (s.setup) return
      if (s.commandOpen || s.approval || s.aboutOpen || s.settingsOpen || s.shortcutsOpen || modalShowing()) return
      for (let i = 0; i < ids.length && i < 9; i++) {
        if (matchShortcut(e, `Mod+${i + 1}`)) {
          e.preventDefault()
          set({ workspace: ids[i] ?? 'prepare' })
          return
        }
      }
      if (matchShortcut(e, 'Mod+B')) {
        e.preventDefault()
        toggleRail('left')
        return
      }
      if (matchShortcut(e, 'Mod+Alt+B')) {
        e.preventDefault()
        toggleRail('right')
        return
      }
      // Mod+/ opens the mimir tab from anywhere, even from a text field
      if (matchShortcut(e, 'Mod+/') && mimirOn()) {
        e.preventDefault()
        setModelMode('mimir')
        return
      }
      if (inTextField(e)) return
      for (const [shortcut, id] of [
        ['Mod+Enter', 'slice'],
        ['Mod+O', 'plate-open'],
        ['Mod+N', 'project-new'],
        ['Mod+Shift+S', 'project-save-as'],
        ['Mod+=', 'zoom-in'],
        ['Mod+-', 'zoom-out'],
        ['Mod+Shift+0', 'view-reset'],
      ] as const) {
        if (matchShortcut(e, shortcut)) {
          e.preventDefault()
          runShortcut(id)
          return
        }
      }
      // The look's own keys: Mod+G slices in the Bambu Studio style, Space opens the command bar in the OrcaSlicer style.
      const c = choiceRef.current
      const look = lookCommandFor(e, keymapFor(c.id, c.overrides?.keys ?? {}), { layers: showsLayers(s), onControl: onControl(e.target) })
      if (look) {
        e.preventDefault()
        if (look !== 'palette') runShortcut(look)
        else if (commandBarMayOpen()) set({ commandOpen: true })
        return
      }
      if ((e.key === 'Delete' || e.key === 'Backspace') && s.workspace === 'prepare' && s.selection) {
        e.preventDefault()
        // With the brim ears tool on, Delete removes the selected ears, never the object (Orca's gizmo does the same).
        if (toolStore.getState().tool === 'brim') void import('./plate/brim-ears').then((m) => m.removeSelectedEars(s.selection!))
        else void runCommand('plate-remove')
      } else if (e.key === '?' && !e.metaKey && !e.ctrlKey && !e.defaultPrevented) {
        set({ shortcutsOpen: true })
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [key])
}

/**
 * Files dropped on the window or opened by file association go onto the plate. It listens before the first paint, so
 * a file handed over at launch starts its open (and the studio's hold, AppState.revealHold) before the studio draws.
 */
function useFileDrops(): void {
  const host = useHost()
  useLayoutEffect(() => {
    let depth = 0
    const enter = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes('Files')) return
      depth++
      set({ dragging: true })
    }
    const leave = () => {
      depth = Math.max(0, depth - 1)
      if (depth === 0) set({ dragging: false })
    }
    const drop = () => {
      depth = 0
      set({ dragging: false })
    }
    window.addEventListener('dragenter', enter)
    window.addEventListener('dragleave', leave)
    window.addEventListener('drop', drop)
    // A drop adds to the plate; a file the system hands over starts a new project.
    const off = host.files.onOpenRequest((refs, how) => {
      set({ workspace: 'prepare' })
      void import('./state/actions').then((m) => m.addFileRefs(host, refs, { fresh: how !== 'drop' }))
    })
    return () => {
      window.removeEventListener('dragenter', enter)
      window.removeEventListener('dragleave', leave)
      window.removeEventListener('drop', drop)
      off()
    }
  }, [host])
}

/** Renders once the workspace's code is in (Suspense holds it back until then), so a waiting chunk toast can show. */
function WorkspaceUp(): null {
  useEffect(() => noteWorkspaceUp(), [])
  return null
}

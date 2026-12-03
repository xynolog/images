"use client";

/**
 * Resource Viewer Page - Minimal Next.js routing wrapper
 *
 * Handles only Next.js routing and initial resource loading.
 * All other concerns (data loading, events, UI state) are handled by ResourceViewerPage.
 */

import { useEffect, useCallback } from 'react';
import { useParams } from 'react-router';
import { useLocale } from '@/i18n/routing';
import { useXynolog, useObservable, useSessionStateUnit, createResourceLoaderStateUnit } from '@xynolog/react-ui';
import { isResourceId, type ResourceId } from '@xynolog/core';
import type { XynologSession } from '@xynolog/sdk';
import { Link, routes } from '@/lib/routing';

// Feature components
import { ResourceLoadingState, ResourceErrorState, ResourceViewerPage } from '@xynolog/react-ui';
import { ToolbarPanels } from '@/components/toolbar/ToolbarPanels';
import NotFound from '../../../not-found';

/**
 * Main page component — routing, session gating, and initial resource load.
 *
 * `useSessionStateUnit` runs its factory exactly once per mount, and React Router
 * keeps this component mounted across BOTH a `:id` param change and an
 * `activeSession$` swap. So the inner component is keyed on the pair
 * `${session.id}:${rId}` — either changing forces a full remount:
 *
 *  - `rId` — otherwise the URL changes and the content stays on the
 *    first-loaded resource (tab-to-tab navigation in the left nav).
 *  - `session.id` — otherwise the loader keeps a DISPOSED client after a KB
 *    switch or a re-authentication, and a disposed cache is inert by B16:
 *    no fetch, no emission, "Loading resource..." forever. `kb.id` is not
 *    enough here; `signIn` rebuilds the session under an unchanged `kb.id`.
 *
 * Rendering is gated on a live session, so the inner component receives a
 * real one as a prop and can never read a session other than the one it is
 * keyed on.
 */
export default function KnowledgeResourcePage() {
  const params = useParams<{ id: string }>();
  const session = useObservable(useXynolog().activeSession$) ?? null;

  // A URL carries any text: an old bookmark, a mistyped address, or nothing
  // at all if the route pattern is ever renamed. Text that is not a resource's
  // id names no resource, which is a not-found and not an error. Asking with
  // the guard is what lets the compiler prove `rId` is an id; `resourceId()`
  // would throw here, in render, and the error boundary would report a
  // failure where nothing failed.
  const rId = params.id;
  if (rId === undefined || !isResourceId(rId)) return <NotFound />;

  // Leaving a resource route on a KB switch is the SWITCH INITIATOR's job
  // (`KnowledgeBasePanel`), not this page's. A latch here cannot work:
  // `KnowledgeLayout` gates `<Outlet />` on a live session, so this component
  // is unmounted the instant `activeSession$` goes null and remounts fresh
  // against the new KB — it never observes the transition it would need to
  // detect. A unit test that renders this page WITHOUT the layout keeps it
  // mounted across the switch, so a latch passes there and is dead in the app.
  if (!session) return <ResourceLoadingState />;

  return <KnowledgeResourcePageInner key={`${session.id}:${rId}`} session={session} rId={rId} />;
}

function KnowledgeResourcePageInner({
  session,
  rId,
}: {
  session: XynologSession;
  rId: ResourceId;
}) {
  const locale = useLocale();

  const streamStatus = useObservable(session.streamState$) ?? 'initial';
  const activeKnowledgeBase = session.kb;

  const loader = useSessionStateUnit(session, (s) => createResourceLoaderStateUnit(s, rId));
  const resource = useObservable(loader?.resource$);
  const isLoading = useObservable(loader?.isLoading$) ?? true;
  const loadError = useObservable(loader?.error$) ?? null;

  // Log error for debugging
  useEffect(() => {
    if (loadError) {
      console.error(`[Document] Resource ${rId} failed to load:`, loadError.message);
    } else if (!isLoading && !resource) {
      console.error(`[Document] Resource ${rId} not found`);
    }
  }, [isLoading, loadError, rId, resource]);

  const refetchDocument = useCallback(async () => {
    loader?.invalidate();
  }, [loader]);

  // Early return: a terminal failure carries the reason, so it beats both the
  // spinner and the generic not-found. Without this branch the load is stuck
  // in "loading" forever — a failed key has no value either.
  if (loadError) {
    return <ResourceErrorState error={loadError} onRetry={refetchDocument} />;
  }
  if (isLoading) {
    return <ResourceLoadingState />;
  }
  if (!resource) {
    return <ResourceErrorState error={new Error(`Resource ${rId} not found`)} onRetry={refetchDocument} />;
  }

  // Render with minimal props - all data loading/events handled inside ResourceViewerPage
  return (
    <ResourceViewerPage
      resource={resource}
      rUri={resource['@id']}
      locale={locale}
      Link={Link}
      routes={routes}
      ToolbarPanels={ToolbarPanels}
      refetchDocument={refetchDocument}
      streamStatus={streamStatus}
      knowledgeBaseName={activeKnowledgeBase.label}
    />
  );
}

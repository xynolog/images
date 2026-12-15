# Browser Authorization

What the Browser knows about what a person may do, which is very little, and the one
permission path it carries.

## What a knowledge base decides

A gateway makes one decision about a request: its token is good, or the answer is 401. It reads
a role only to decide who may emit a channel, which follows from what the channel is, not from
what a person may do: any principal may send a request, and only a service may announce what the
record keeps ([RBAC](https://github.com/xynolog/protocol/blob/main/contract/RBAC.md)). Accounts,
and any roles they hold, live at the knowledge base's identity provider.

So the Browser has nothing to check before it acts. A component attempts the action and handles
the error.

## What the session knows: who, not what

The active session's `user$` emits exactly what `GET /api/users/me` returns:

```typescript
import { useXynolog, useObservable } from '@xynolog/react-ui';

const session = useObservable(useXynolog().activeSession$);
const user = useObservable(session?.user$);
// { did, email, name, image, domain } — and nothing else
```

The `did` is the identity: it is what the bus stamps on every event and what a client compares
against to recognise its own work. The rest is for display.

There is no `isAdmin` and no `isModerator`, on the session or anywhere else. A component that
gates on a role flag is gating on `undefined`.

```tsx
function MyComponent() {
  const session = useObservable(useXynolog().activeSession$);
  const me = useObservable(session?.user$);

  // Recognise this viewer's own work in the data.
  const mine = annotations.filter((a) => a.creator?.['@id'] === me?.did);

  return <p>{mine.length} of these annotations are yours</p>;
}
```

## The permission-denied path

The Browser handles a 403 from end to end. A gateway sends one only to an emit on a channel the
principal may not emit ([RBAC § Who may emit a channel](https://github.com/xynolog/protocol/blob/main/contract/RBAC.md#who-may-emit-a-channel));
every other refusal is a 401. The path is tested, and it is where that refusal arrives.

```mermaid
flowchart TD
    A[A call is answered 403] --> C[APIError, code forbidden, on session.errors$]
    C --> D[XynologBrowser observes it]
    D --> E[signals.notifyPermissionDenied]
    E --> G[PermissionDeniedModal shows]
```

1. **The transport** (`@xynolog/http-transport`) throws an `APIError` with status 403 and code
   `forbidden`, and republishes it on the session's `errors$`.
2. **`XynologBrowser`** (`@xynolog/sdk`) observes the active session's errors and raises the
   signal:

   ```typescript
   // inside XynologBrowser, observing the session's transport errors
   declare const signals: SessionSignals; // the session's signals

   session.errors$.subscribe((err) => {
     if (err.code === 'unauthorized') {
       void session.refresh(session.token$.getValue());
     } else if (err.code === 'forbidden') {
       signals.notifyPermissionDenied(err.message);
     }
   });
   ```

3. **`PermissionDeniedModal`** (`@xynolog/react-ui`), mounted in `AuthShell` beside
   `SessionEndedModal`, reads `permissionDenied$` from `activeSignals$` and shows. Its own copy
   is in the person's language; beneath it is the refusal's message, unaltered and marked as the
   knowledge base's. It offers going back, going home, and signing in as someone else, and
   dismissing it clears the signal (`acknowledgePermissionDenied`).

A 401 does not take this path. `session.refresh()` renews the token in silence, or the session
ends and `SessionEndedModal` says why ([Authentication](AUTHENTICATION.md)).

A call that is refused still rejects where it was made:

```typescript
try {
  await xynolog.mark.delete(resourceId, annotationId);
} catch (error) {
  if (error instanceof APIError && error.status === 403) {
    // Already routed to SessionSignals: the modal is showing.
  }
}
```

When no session is active, as on the landing page, `activeSignals$` is `null` and nothing is
raised.

## Testing it

Raise the signal on a test browser and render the modal against it. This is the pattern of
[`@xynolog/react-ui/src/components/modals/__tests__/PermissionDeniedModal.test.tsx`](https://github.com/xynolog/sdk/blob/main/typescript/react-ui/src/components/modals/__tests__/PermissionDeniedModal.test.tsx), which also
replaces `@headlessui/react`'s `Dialog` and `Transition` with plain elements:

```tsx
import { renderWithProviders, createTestBrowserWithSignals, screen } from '@xynolog/react-ui/test-utils';

const SAID = 'Archiving needs the curator role.';

describe('Authorization', () => {
  it("shows the knowledge base's refusal beneath the modal's own copy", () => {
    renderWithProviders(<PermissionDeniedModal />, {
      browser: createTestBrowserWithSignals({ permissionDenied: { detail: SAID } }),
    });

    expect(screen.getByText(SAID).tagName).toBe('BLOCKQUOTE');
  });
});
```

## When the modal does not appear

- **Was there a 403?** A Xynolog gateway answers 403 only to an emit on a channel the principal
  may not emit. Every other refusal is a 401, which does not show the modal.
- **Is the page inside the protected layout?** `AuthShell` mounts only around `know/` and
  `moderate/`. Outside it the modal is not mounted.
- **Did the error reach `session.errors$`?** That stream is what drives the signal.

## Related

- [Authentication](AUTHENTICATION.md): sessions, 401s and the session-ended path
- [RBAC](https://github.com/xynolog/protocol/blob/main/contract/RBAC.md): the one decision a gateway makes, and the two service roles
- [`APIError`](https://github.com/xynolog/sdk/blob/main/typescript/http-transport/docs/API-Reference.md#apierror): the transport's error

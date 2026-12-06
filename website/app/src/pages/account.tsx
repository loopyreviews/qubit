// The person only: who they are, their key fingerprint, two-factor, sign out.
import { useEffect, useState } from "react";
import { keyFingerprint } from "../auth/fingerprint.ts";
import { Avatar, Badge, Button } from "../components/controls.tsx";
import { Bone, Card, PageHeader } from "../components/page.tsx";
import { displayName } from "../lib/format.ts";
import { navigate } from "../router.ts";
import { useSession } from "../session.tsx";

export function AccountPage() {
  const { account, signOut } = useSession();
  // undefined while it is worked out; null when there are no keys or it failed.
  const [fingerprint, setFingerprint] = useState<string | null | undefined>(undefined);
  const [leaving, setLeaving] = useState(false);

  useEffect(() => {
    if (account?.public_keys) {
      keyFingerprint(account.public_keys).then(setFingerprint, () => setFingerprint(null));
    }
  }, [account]);

  if (!account) {
    return null;
  }
  const name = displayName(account);
  return (
    <>
      <PageHeader title="Profile" />
      <div className="profile-hero">
        <Avatar name={name} size={56} />
        <div className="profile-who">
          <h2>{name}</h2>
          <p>{account.email}</p>
        </div>
      </div>
      <Card className="settings">
        {fingerprint || (fingerprint === undefined && account.public_keys) ? (
          <div className="setting">
            <div className="setting-label">
              <span className="setting-name">Key fingerprint</span>
              <span className="setting-why">Admins compare it before sharing vault keys with you.</span>
            </div>
            <span className="setting-value">{fingerprint ? <span className="mono-pill">{fingerprint}</span> : <Bone w={168} h={20} />}</span>
          </div>
        ) : null}
        <div className="setting">
          <div className="setting-label">
            <span className="setting-name">Two-factor</span>
            {account.totp_enabled ? null : <span className="setting-why">Turn it on in the Qubit app.</span>}
          </div>
          <span className="setting-value">{account.totp_enabled ? <Badge tone="green">ON</Badge> : <Badge tone="grey">OFF</Badge>}</span>
        </div>
        <div className="setting">
          <span className="setting-name">Session</span>
          <span className="setting-value">
            <Button
              tone="secondary"
              icon="logout"
              busy={leaving}
              onClick={async () => {
                setLeaving(true);
                await signOut();
                navigate("/signin", { replace: true });
              }}
            >
              Sign out
            </Button>
          </span>
        </div>
      </Card>
    </>
  );
}

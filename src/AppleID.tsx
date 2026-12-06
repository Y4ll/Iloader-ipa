import { useEffect, useState } from "react";
import "./AppleID.css";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { load } from "@tauri-apps/plugin-store";
import { Modal } from "./components/Modal";
import { toast } from "sonner";
import { useStore } from "./StoreContext";
import { useError } from "./ErrorContext";
import { Certificate } from "./pages/Certificates";
import { useTranslation } from "react-i18next";
import { Dropdown } from "./components/Dropdown";

type TeamInfo = {
  teamId: string;
  name: string | null;
  type: string | null;
  selected: boolean;
};

const storePromise = load("data.json");

export const AppleID = ({
  loggedInAs,
  setLoggedInAs,
  noKeyringAvailable,
}: {
  loggedInAs: string | null;
  setLoggedInAs: (id: string | null) => void;
  noKeyringAvailable: boolean;
}) => {
  const { t } = useTranslation();
  const [storedIds, setStoredIds] = useState<string[]>([]);
  const [forceUpdateIds, setForceUpdateIds] = useState<number>(0);
  const [emailInput, setEmailInput] = useState<string>("");
  const [passwordInput, setPasswordInput] = useState<string>("");
  const [saveCredentials, setSaveCredentials] = useState<boolean>(false);
  const [tfaOpen, setTfaOpen] = useState<boolean>(false);
  const [tfaCode, setTfaCode] = useState<string>("");
  const [addAccountOpen, setAddAccountOpen] = useState<boolean>(false);
  const [anisetteServer] = useStore<string>(
    "anisetteServer3-1",
    "mac-ani.jkcoxson.com",
  );
  const [certs, setCerts] = useState<Certificate[] | null>(null);
  const [selectedSerials, setSelectedSerials] = useState<string[]>([]);
  const [chooseCertsOpen, setChooseCertsOpen] = useState<boolean>(false);
  const { err } = useError();
  const [teams, setTeams] = useState<TeamInfo[]>([]);

  // Load the developer teams of the signed-in account (to pick one if several).
  useEffect(() => {
    if (!loggedInAs) {
      setTeams([]);
      return;
    }
    let cancelled = false;
    invoke<TeamInfo[]>("list_teams")
      .then((list) => {
        if (!cancelled) setTeams(list);
      })
      .catch((e) => console.warn("Unable to list teams:", e));
    return () => {
      cancelled = true;
    };
  }, [loggedInAs]);

  useEffect(() => {
    let getLoggedInAs = async () => {
      let account = await invoke<string | null>("logged_in_as");
      setLoggedInAs(account);
    };
    let getStoredIds = async () => {
      const store = await storePromise;
      let ids = (await store.get<string[]>("ids")) ?? [];
      setStoredIds(ids);
    };

    getLoggedInAs();
    getStoredIds();
  }, [forceUpdateIds]);

  useEffect(() => {
    setSelectedSerials(certs?.map((c) => c.serialNumber) ?? []);
  }, [certs]);

  // Register backend event listeners. Safe under React StrictMode: if the
  // effect is cleaned up before `listen` resolves, we unlisten immediately.
  useEffect(() => {
    let cancelled = false;
    const unlisteners: Array<() => void> = [];
    const register = async <T,>(
      event: string,
      handler: (payload: T) => void,
    ) => {
      const unlistenFn = await listen<T>(event, (e) => handler(e.payload));
      if (cancelled) unlistenFn();
      else unlisteners.push(unlistenFn);
    };

    register("2fa-required", () => setTfaOpen(true));
    register<Certificate[]>("max-certs-reached", (payload) => setCerts(payload));

    return () => {
      cancelled = true;
      unlisteners.forEach((fn) => fn());
    };
  }, []);

  return (
    <>
      <h2 style={{ marginTop: 0 }}>{t("apple_id.title")}</h2>
      <div className="credentials-container">
        {loggedInAs && (
          <div className="logged-in-as card green">
            <div className="logged-info">
              <span className="logged-label">{t("apple_id.logged_in_as")}</span>
              <span className="logged-value">{loggedInAs}</span>
            </div>
            {teams.length > 1 && (
              <Dropdown
                label={t("apple_id.team")}
                labelId="team-label"
                options={teams.map((team) => ({
                  value: team.teamId,
                  label: `${team.name ?? team.teamId}${team.type ? ` (${team.type})` : ""}`,
                }))}
                value={teams.find((team) => team.selected)?.teamId ?? ""}
                onChange={async (teamId) => {
                  await invoke("set_team", { teamId });
                  setTeams((prev) =>
                    prev.map((team) => ({
                      ...team,
                      selected: team.teamId === teamId,
                    })),
                  );
                }}
              />
            )}
            <div className="action-row">
              <button
                type="button"
                className="action-button danger"
                onClick={async () => {
                  let promise = async () => {
                    await invoke("invalidate_account");
                    setForceUpdateIds((v) => v + 1);
                  };
                  toast.promise(promise, {
                    loading: t("apple_id.signing_out"),
                    error: (e) => err(t("apple_id.sign_out_failed"), e),
                    success: t("apple_id.signed_out_success"),
                  });
                }}
              >
                {t("apple_id.sign_out")}
              </button>
            </div>
          </div>
        )}
        {storedIds.length > 0 && (
          <div className="stored-ids">
            <h3 style={{ margin: 0 }}>{t("apple_id.saved_logins")}</h3>
            <div className="stored-container card">
              {storedIds.map((id) => (
                <div key={id} className="stored">
                  <div className="stored-email">{id}</div>
                  <div className="action-row">
                    {!loggedInAs && (
                      <button
                        type="button"
                        className="action-button primary"
                        onClick={() => {
                          let promise = async () => {
                            await invoke("login_stored", {
                              email: id,
                              anisetteServer,
                            });
                            setForceUpdateIds((v) => v + 1);
                          };
                          toast.promise(promise, {
                            loading: t("apple_id.logging_in"),
                            success: t("apple_id.logged_in_success"),
                            error: (e) => err(t("apple_id.login_failed"), e),
                          });
                        }}
                      >
                        {t("apple_id.sign_in")}
                      </button>
                    )}
                    <button
                      type="button"
                      className="action-button danger"
                      onClick={async () => {
                        let promise = async () => {
                          await invoke("delete_account", { email: id });
                          setForceUpdateIds((v) => v + 1);
                        };
                        toast.promise(promise, {
                          loading: t("apple_id.deleting"),
                          error: (e) => err(t("apple_id.deletion_failed"), e),
                          success: t("apple_id.deleted_success"),
                        });
                      }}
                    >
                      {t("common.delete")}
                    </button>
                  </div>
                </div>
              ))}
              {!addAccountOpen && (
                <div
                  className="stored add-account"
                  onClick={() => {
                    setAddAccountOpen(true);
                  }}
                >
                  {t("apple_id.add_account")}
                </div>
              )}
            </div>
          </div>
        )}
        {((loggedInAs === null && storedIds.length === 0) ||
          addAccountOpen) && (
          <div className="new-login">
            {storedIds.length > 0 && <h3>{t("apple_id.new_login")}</h3>}
            <form
              className="credentials"
              onSubmit={async (e) => {
                e.preventDefault();
                if (!emailInput || !passwordInput) {
                  toast.warning(t("apple_id.enter_email_password"));
                  return;
                }
                // if (!emailInput.includes("@")) {
                //   toast.warning(t("apple_id.valid_email"));
                //   return;
                // }
                let promise = async () => {
                  await invoke("login_new", {
                    email: emailInput,
                    password: passwordInput,
                    saveCredentials: saveCredentials,
                    anisetteServer,
                  });
                  setForceUpdateIds((v) => v + 1);
                };
                toast.promise(promise, {
                  loading: t("apple_id.logging_in"),
                  success: t("apple_id.logged_in_success"),
                  error: (e) => err(t("apple_id.login_failed"), e),
                });
              }}
            >
              <input
                type="text"
                placeholder={t("apple_id.email_placeholder")}
                value={emailInput}
                onChange={(e) => setEmailInput(e.target.value)}
              />
              <input
                type="password"
                placeholder={t("apple_id.password_placeholder")}
                value={passwordInput}
                onChange={(e) => setPasswordInput(e.target.value)}
              />
              {noKeyringAvailable ? (
                <p className="settings-hint credentials-warning">
                  {t("apple_id.no_keyring_available")}
                </p>
              ) : (
                <div className="save-credentials">
                  <input
                    type="checkbox"
                    id="save-credentials"
                    checked={saveCredentials}
                    onChange={(e) => setSaveCredentials(e.target.checked)}
                  />
                  <label htmlFor="save-credentials">
                    {t("apple_id.save_credentials")}
                  </label>
                </div>
              )}
              <button type="submit">{t("apple_id.login")}</button>
              {addAccountOpen && storedIds.length > 0 && (
                <button
                  type="button"
                  onClick={() => {
                    setAddAccountOpen(false);
                  }}
                >
                  {t("common.cancel")}
                </button>
              )}
            </form>
          </div>
        )}
      </div>
      <Modal sizeFit isOpen={tfaOpen} zIndex={2000}>
        <h2>{t("apple_id.two_factor_title")}</h2>
        <p>{t("apple_id.two_factor_prompt")}</p>
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (tfaCode.length !== 6) {
              toast.warning(t("apple_id.valid_6digit"));
              return;
            }
            await emit("2fa-recieved", tfaCode);
            setTfaOpen(false);
            setTfaCode("");
          }}
        >
          <input
            type="text"
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={6}
            autoFocus
            placeholder={t("apple_id.verification_placeholder")}
            value={tfaCode}
            onChange={(e) => setTfaCode(e.target.value.replace(/\D/g, ""))}
            style={{ marginRight: "0.5em" }}
          />
          <button type="submit">{t("apple_id.submit")}</button>
        </form>
      </Modal>
      <Modal sizeFit isOpen={certs !== null} zIndex={2000}>
        <h2 className="cert-header">{t("apple_id.max_certs_title")}</h2>
        <p className="certs-desc">{t("apple_id.max_certs_desc")}</p>
        <p
          className="certs-see"
          role="button"
          tabIndex={0}
          onClick={() => setChooseCertsOpen((v) => !v)}
        >
          {chooseCertsOpen
            ? t("apple_id.hide_certificate_list")
            : t("apple_id.choose_what_to_revoke")}
        </p>
        {chooseCertsOpen && certs && (
          <div className="certs-list">
            {certs.map((cert) => (
              <div
                key={cert.serialNumber}
                className="cert-item"
                onClick={() => {
                  setSelectedSerials((prev) => {
                    if (prev.includes(cert.serialNumber)) {
                      return prev.filter((s) => s !== cert.serialNumber);
                    } else {
                      return [...prev, cert.serialNumber];
                    }
                  });
                }}
              >
                <input
                  type="checkbox"
                  id={cert.serialNumber}
                  name={cert.serialNumber}
                  value={cert.serialNumber}
                  checked={selectedSerials.includes(cert.serialNumber)}
                  readOnly
                />
                <label htmlFor={cert.serialNumber}>
                  {cert.name} - {cert.machineName}
                </label>
              </div>
            ))}
          </div>
        )}
        <div className="certs-buttons">
          <button
            className="action-button primary"
            onClick={async () => {
              await emit(
                "max-certs-response",
                selectedSerials.length > 0 ? selectedSerials : null,
              );
              setCerts(null);
              setChooseCertsOpen(false);
            }}
          >
            {t("apple_id.continue")}
          </button>
          <button
            className="action-button danger"
            onClick={async () => {
              await emit("max-certs-response", null);
              setCerts(null);
              setChooseCertsOpen(false);
            }}
          >
            {t("common.cancel")}
          </button>
        </div>
      </Modal>
    </>
  );
};

import { useEffect, useMemo, useState } from "react";
import { projectExecutionView, type ExecutionViewModel } from "../../app/executionViewModel";
import { useExecutionStatus } from "../../app/useExecutionStatus";
import type { EventRecord } from "../../app/model";
import { runtime } from "../../app/runtimeAdapter";
import { useI18n, type MessageKey } from "../../i18n/i18n";
import { eventTitle } from "../events/eventText";

export type OverviewState = ExecutionViewModel["overviewState"];

const stateKeys: Record<OverviewState, { title: MessageKey; status: MessageKey }> = {
  normal: { title: "overview.normalTitle", status: "overview.normal" },
  inactive: { title: "overview.inactiveTitle", status: "overview.inactive" },
  problem: { title: "overview.problemTitle", status: "overview.problem" },
};

export function timeText(timestamp: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(timestamp));
}

export function clockText(timestamp: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false }).format(new Date(timestamp));
}

/* The overview reads the execution status once and the recent activity feed,
   and projects both into the service summary on the overview page. */
export function useOverviewModel() {
  const { locale, t } = useI18n();
  const { status: execution, load } = useExecutionStatus();
  const [activities, setActivities] = useState<ReadonlyArray<EventRecord>>([]);
  const [expanded, setExpanded] = useState(false);
  const [folderMessage, setFolderMessage] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    void load().catch(() => undefined);
    const refresh = () => {
      void runtime().loadRecentActivity().then((nextActivities) => {
        if (active) setActivities(nextActivities.slice(-5));
      }).catch(() => undefined);
    };
    refresh();
    const unsubscribe = runtime().subscribeEventLog(refresh);
    return () => { active = false; unsubscribe(); };
  }, [load]);

  const view = useMemo(() => projectExecutionView(execution, null), [execution]);
  const state = view.overviewState;
  const newestFirst = useMemo(() => [...activities].reverse(), [activities]);
  const latestApplied = newestFirst.find((entry) => entry.code === "profile-applied");
  const activityMessage = (entry: EventRecord) => eventTitle(t, locale, entry);
  const openFolder = async () => {
    setFolderMessage(null);
    try {
      setFolderMessage(await runtime().openLogFolder());
    } catch {
      setFolderMessage(t("overview.logFolderFailed"));
    }
  };
  const activeProfile = execution?.activeProfile ?? null;
  const activeProfileName = view.activeProfileDisplay.name;
  const lastAppliedText = latestApplied ? t("overview.todayAt", { time: timeText(latestApplied.ts, locale) }) : t("overview.noLastApplied");

  return {
    activeProfile,
    activeProfileName,
    activities,
    activityMessage,
    execution,
    expanded,
    folderMessage,
    lastAppliedText,
    latestApplied,
    locale,
    newestFirst,
    openFolder,
    setExpanded,
    state,
    stateTitle: t(stateKeys[state].title),
    stateText: t(stateKeys[state].status),
    t,
    view,
  };
}

export type OverviewModel = ReturnType<typeof useOverviewModel>;

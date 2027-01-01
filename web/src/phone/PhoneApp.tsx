import { useCallback, useEffect, useState } from "react";
import { CallPage } from "./CallPage";
import { ChatPage } from "./ChatPage";
import { DevicesSheet } from "./DevicesSheet";
import { HomePage, type Tab } from "./HomePage";
import { PairPage } from "./PairPage";
import { ReviewPage } from "./ReviewPage";
import { TaskSheet, type Inside } from "./TaskSheet";
import { askPhone, channelOf, useComputers } from "./link";
import { meetChats } from "./store";

/** Where the user is. Each step is one in the history, so that the back gesture undoes it. */
export interface Place {
  tab: Tab;
  chat?: { computer: string; channel: string };
  run?: { computer: string; id: number; inside?: Inside };
  review?: { computer: string; id: number };
  devices?: boolean;
  pairing?: boolean;
  /** The camera is open. */
  scanning?: boolean;
}

const placeNow = (): Place => (window.history.state as Place | null) ?? { tab: "chats" };

export function PhoneApp() {
  const computers = useComputers();
  // A restored history entry must never turn the microphone back on.
  const [calling, setCalling] = useState(false);
  const [place, setPlace] = useState<Place>(placeNow);
  useEffect(() => {
    const back = () => {
      setCalling(false);
      setPlace(placeNow());
    };
    window.addEventListener("popstate", back);
    return () => window.removeEventListener("popstate", back);
  }, []);
  const go = useCallback((next: Partial<Place>) => {
    const place = { ...placeNow(), ...next };
    window.history.pushState(place, "");
    setPlace(place);
  }, []);
  const back = useCallback(() => window.history.back(), []);
  const turn = useCallback((tab: Tab) => {
    // The tabs are beside each other, so there is no way back from one to the other.
    window.history.replaceState({ tab }, "");
    setPlace({ tab });
  }, []);

  useEffect(() => {
    if (computers) meetChats(computers);
  }, [computers]);

  // A notification leads to a chat, or to a task in it: `computer/channel#task`.
  useEffect(() => {
    const look = async () => {
      if (calling || document.visibilityState !== "visible") return;
      const opened = await askPhone<{ open?: string }>("opened");
      const found = /^([^/]+)\/([^#]+)(?:#(\d+))?$/.exec(opened?.open ?? "");
      if (!found) return;
      const [, computer, channel, run] = found;
      // One step each, so that the way back leads through the chat.
      const chat = /^(bot|group):/.test(channel) ? { computer, channel } : undefined;
      const here = placeNow();
      if (chat && (here.chat?.channel !== channel || here.chat.computer !== computer || here.run || here.review || here.devices || here.pairing)) {
        go({ chat, run: undefined, review: undefined, devices: false, pairing: false });
      }
      if (run) go({ run: { computer, id: Number(run) }, devices: false, pairing: false });
    };
    void look();
    document.addEventListener("visibilitychange", look);
    window.addEventListener("focus", look);
    return () => {
      document.removeEventListener("visibilitychange", look);
      window.removeEventListener("focus", look);
    };
  }, [go, calling]);

  const chatting = computers?.find(c => c.id === place.chat?.computer);
  const bot = chatting?.bots.find(b => b.kind !== "group" && channelOf(b) === place.chat?.channel);
  useEffect(() => {
    if (calling && (!bot || chatting?.state === "unpaired")) back();
  }, [calling, bot, chatting?.state, back]);

  if (!computers) return null;
  if (computers.length === 0 || place.pairing) {
    return (
      <PairPage
        first={computers.length === 0}
        scanning={!!place.scanning}
        onScan={() => go({ scanning: true })}
        onBack={back}
        onPaired={() => turn("chats")}
      />
    );
  }
  const of = (id: string | undefined) => computers.find((c) => c.id === id);
  const working = of(place.run?.computer);
  const reviewing = of(place.review?.computer);
  return (
    <>
      <div className="contents" inert={calling}>
        <HomePage
          computers={computers}
          tab={place.tab}
          onTab={turn}
          onChat={(computer, channel) => go({ chat: { computer, channel } })}
          onRun={(computer, id) => go({ run: { computer, id } })}
          onReview={(computer, id) => go({ review: { computer, id } })}
          onDevices={() => go({ devices: true })}
        />
        {chatting && place.chat && (
          <ChatPage
            key={`${chatting.id}/${place.chat.channel}`}
            computer={chatting}
            channel={place.chat.channel}
            several={computers.length > 1}
            onCall={() => { go({}); setCalling(true); }}
            onBack={back}
            onRun={(id) => go({ run: { computer: chatting.id, id } })}
          />
        )}
      </div>
      {calling && chatting && bot && <CallPage computer={chatting} bot={bot} onBack={back} />}
      {reviewing && place.review && (
        <ReviewPage key={`${reviewing.id}/${place.review.id}`} computer={reviewing} id={place.review.id} onBack={back} onDone={back} />
      )}
      <TaskSheet
        computer={working}
        id={place.run?.id}
        inside={place.run?.inside ?? null}
        chatOpen={place.chat?.channel}
        onInside={(inside) => place.run && go({ run: { ...place.run, inside } })}
        onClose={back}
        onChat={(channel) => go({ run: undefined, chat: { computer: place.run?.computer ?? "", channel } })}
      />
      <DevicesSheet open={!!place.devices} computers={computers} onClose={back} onPair={() => go({ devices: false, pairing: true })} />
    </>
  );
}

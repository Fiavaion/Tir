// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Watches the bridge folder from the editor tick, as tir_bridge.py's _tick does: a new latest.json seq is imported
// and answered with ack.json, a new pull.json is answered with pull/ and pull-ack.json. While it watches it keeps
// <bridge root>/tir-plugin.json fresh, and tir_bridge.py skips its own polling while that file is fresh.
#pragma once

#include "CoreMinimal.h"
#include "Containers/Ticker.h"
#include "Dom/JsonObject.h"
#include "TirBridgeProtocol.h"

class FTirBridgeWatcher
{
public:
	~FTirBridgeWatcher();

	/** Start polling (unless the Python bridge was chosen in the settings). */
	void Start();
	/** Stop polling and take the flag file away. */
	void Stop();
	bool IsTicking() const { return TickHandle.IsValid(); }
	/** Polling and not left to the Python bridge. */
	bool IsWatching() const;

	/** Hand the folder to tir_bridge.py (true) or take it back (false); saved in the settings. */
	void SetUsePythonBridge(bool bUsePython);
	bool UsesPythonBridge() const;

	/**
	 * Import the push in `Folder` if it is new (or always, with bForce). The ack written, or null. Layers left without a
	 * confirmed material or meshes are logged; with `bAsk` (the watcher's own polling, never a script) and an
	 * interactive editor the set-up window opens for them.
	 */
	TSharedPtr<FJsonObject> ProcessPush(const FString& Folder, bool bForce, bool bAsk = false);
	/** Answer the pull request in `Folder` if it is new (or always, with bForce). The pull ack written, or null. */
	TSharedPtr<FJsonObject> ProcessPull(const FString& Folder, bool bForce);
	/** "Pull to Tír": export the landscape now for the pull request in the active layer folder (or a new one). */
	TSharedPtr<FJsonObject> PullNow();

	FString Root() const;
	TirBridge::EBridgeRootSource RootSource() const;
	/** The layer folder of the last push seen, else <root>/Tir. */
	FString ActiveLayerFolder() const;

	/** The panel's status: the last push in one line, and every push and pull so far. */
	const FString& LastPushStatus() const { return LastStatus; }
	const TArray<FString>& History() const { return HistoryLines; }
	FSimpleMulticastDelegate& OnChanged() { return Changed; }

private:
	struct FFolderState
	{
		bool bSeqKnown = false;
		TSharedPtr<FJsonValue> Seq;
		FString AckedBad;
		FString LoggedBad;
	};

	bool Tick(float DeltaTime);
	void PollAll();
	void WriteFlag(bool bActive);
	void DeleteFlag();
	void Note(const FString& Line);
	TArray<FString> LayerFolders() const;

	TMap<FString, FFolderState> States;
	FTSTicker::FDelegateHandle TickHandle;
	double LastPoll = 0.0;
	double LastFlag = 0.0;
	bool bBusy = false;
	FString LastLayerFolder;
	FString LastStatus;
	TArray<FString> HistoryLines;
	FSimpleMulticastDelegate Changed;
};

// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Modules/ModuleInterface.h"

class FTirBridgeWatcher;
class SDockTab;
class FSpawnTabArgs;

class FTirBridgeModule : public IModuleInterface
{
public:
	virtual void StartupModule() override;
	virtual void ShutdownModule() override;

	static FTirBridgeModule& Get();
	static bool IsLoaded();

	FTirBridgeWatcher& Watcher() { return *WatcherPtr; }

private:
	TSharedRef<SDockTab> SpawnTab(const FSpawnTabArgs& Args);
	void RegisterMenus();

	TUniquePtr<FTirBridgeWatcher> WatcherPtr;
};

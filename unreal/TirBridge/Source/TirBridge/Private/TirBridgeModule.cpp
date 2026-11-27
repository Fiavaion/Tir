// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirBridgeModule.h"

#include "Framework/Application/SlateApplication.h"
#include "Framework/Docking/TabManager.h"
#include "Misc/CommandLine.h"
#include "Misc/Parse.h"
#include "Modules/ModuleManager.h"
#include "STirBridgePanel.h"
#include "Styling/AppStyle.h"
#include "TirBridgeWatcher.h"
#include "ToolMenus.h"
#include "Widgets/Docking/SDockTab.h"

#define LOCTEXT_NAMESPACE "TirBridge"

static const FName TirTabName(TEXT("TirBridge"));

void FTirBridgeModule::StartupModule()
{
	WatcherPtr = MakeUnique<FTirBridgeWatcher>();
	FGlobalTabmanager::Get()->RegisterNomadTabSpawner(TirTabName, FOnSpawnTab::CreateRaw(this, &FTirBridgeModule::SpawnTab))
		.SetDisplayName(LOCTEXT("TabTitle", "Tír"))
		.SetTooltipText(LOCTEXT("TabTooltip", "The live link from Tír: push status, pull to Tír, and the Python bridge fallback."))
		.SetIcon(FSlateIcon(FAppStyle::GetAppStyleSetName(), "LevelEditor.Tabs.Details"));
	UToolMenus::RegisterStartupCallback(FSimpleMulticastDelegate::FDelegate::CreateRaw(this, &FTirBridgeModule::RegisterMenus));

	// Tests and commandlets drive the bridge themselves (UTirBridgeLibrary); -TirBridgeNoWatch keeps the tick off.
	if (!IsRunningCommandlet() && !FParse::Param(FCommandLine::Get(), TEXT("TirBridgeNoWatch")))
	{
		WatcherPtr->Start();
	}
}

void FTirBridgeModule::ShutdownModule()
{
	UToolMenus::UnRegisterStartupCallback(this);
	UToolMenus::UnregisterOwner(this);
	if (FSlateApplication::IsInitialized())
	{
		FGlobalTabmanager::Get()->UnregisterNomadTabSpawner(TirTabName);
	}
	if (WatcherPtr)
	{
		WatcherPtr->Stop();
		WatcherPtr.Reset();
	}
}

FTirBridgeModule& FTirBridgeModule::Get()
{
	return FModuleManager::LoadModuleChecked<FTirBridgeModule>(TEXT("TirBridge"));
}

bool FTirBridgeModule::IsLoaded()
{
	return FModuleManager::Get().IsModuleLoaded(TEXT("TirBridge"));
}

TSharedRef<SDockTab> FTirBridgeModule::SpawnTab(const FSpawnTabArgs&)
{
	return SNew(SDockTab)
		.TabRole(ETabRole::NomadTab)
		[
			SNew(STirBridgePanel, *WatcherPtr)
		];
}

void FTirBridgeModule::RegisterMenus()
{
	FToolMenuOwnerScoped Owner(this);
	UToolMenu* Menu = UToolMenus::Get()->ExtendMenu("LevelEditor.MainMenu.Window");
	FToolMenuSection& Section = Menu->FindOrAddSection("TirBridge", LOCTEXT("MenuSection", "Tír"));
	Section.AddMenuEntry(
		"OpenTirBridge",
		LOCTEXT("MenuEntry", "Tír"),
		LOCTEXT("MenuEntryTooltip", "Open the Tír tab: the bridge folder, the last push and Pull to Tír."),
		FSlateIcon(FAppStyle::GetAppStyleSetName(), "LevelEditor.Tabs.Details"),
		FUIAction(FExecuteAction::CreateLambda([]() { FGlobalTabmanager::Get()->TryInvokeTab(TirTabName); })));
}

#undef LOCTEXT_NAMESPACE

IMPLEMENT_MODULE(FTirBridgeModule, TirBridge)

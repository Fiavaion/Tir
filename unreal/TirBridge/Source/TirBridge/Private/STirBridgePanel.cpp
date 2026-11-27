// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "STirBridgePanel.h"

#include "Editor.h"
#include "Engine/Selection.h"
#include "HAL/FileManager.h"
#include "HAL/PlatformProcess.h"
#include "IDetailsView.h"
#include "Landscape.h"
#include "Modules/ModuleManager.h"
#include "PropertyEditorModule.h"
#include "Styling/AppStyle.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeSettings.h"
#include "TirBridgeWatcher.h"
#include "TirFoliageImporter.h"
#include "TirSetupActions.h"
#include "Widgets/Input/SButton.h"
#include "Widgets/Input/SCheckBox.h"
#include "Widgets/Layout/SBorder.h"
#include "Widgets/Layout/SBox.h"
#include "Widgets/Layout/SSplitter.h"
#include "Widgets/Layout/SWrapBox.h"
#include "Widgets/SBoxPanel.h"
#include "Widgets/Text/STextBlock.h"
#include "Widgets/Views/STableRow.h"

#define LOCTEXT_NAMESPACE "TirBridge"

void STirBridgePanel::Construct(const FArguments&, FTirBridgeWatcher& InWatcher)
{
	Watcher = &InWatcher;
	ChangedHandle = Watcher->OnChanged().AddSP(this, &STirBridgePanel::Refresh);
	SelectionHandle = USelection::SelectionChangedEvent.AddSP(this, &STirBridgePanel::OnSelectionChanged);

	FPropertyEditorModule& PropertyEditor = FModuleManager::LoadModuleChecked<FPropertyEditorModule>(TEXT("PropertyEditor"));
	FDetailsViewArgs Args;
	Args.bAllowSearch = true;
	Args.bHideSelectionTip = true;
	Args.bShowOptions = false;
	Args.bShowPropertyMatrixButton = false;
	Args.NameAreaSettings = FDetailsViewArgs::HideNameArea;
	Details = PropertyEditor.CreateDetailView(Args);
	Details->OnFinishedChangingProperties().AddSP(this, &STirBridgePanel::OnSetupEdited);

	ChildSlot
	[
		SNew(SBorder)
		.BorderImage(FAppStyle::GetBrush("ToolPanel.GroupBorder"))
		.Padding(8.0f)
		[
			SNew(SVerticalBox)

			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 2)
			[
				SNew(STextBlock)
				.Font(FAppStyle::GetFontStyle("BoldFont"))
				.Text(LOCTEXT("FolderLabel", "Bridge folder"))
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 2)
			[
				SNew(SHorizontalBox)
				+ SHorizontalBox::Slot().FillWidth(1.0f).VAlign(VAlign_Center)
				[
					SNew(STextBlock)
					.AutoWrapText(true)
					.Text_Lambda([this]() { return FText::FromString(Watcher->Root()); })
					.ToolTipText_Lambda([this]() { return TirBridge::DescribeRootSource(Watcher->RootSource()); })
				]
				+ SHorizontalBox::Slot().AutoWidth().Padding(6, 0, 0, 0)
				[
					SNew(SButton)
					.Text(LOCTEXT("OpenFolder", "Open folder"))
					.ToolTipText(LOCTEXT("OpenFolderTip", "Show the bridge folder in the file browser."))
					.OnClicked_Lambda([this]()
					{
						const FString Root = Watcher->Root();
						IFileManager::Get().MakeDirectory(*Root, true);
						FPlatformProcess::ExploreFolder(*Root);
						return FReply::Handled();
					})
				]
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 8)
			[
				SNew(STextBlock)
				.ColorAndOpacity(FSlateColor::UseSubduedForeground())
				.Text_Lambda([this]() { return TirBridge::DescribeRootSource(Watcher->RootSource()); })
			]

			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 2)
			[
				SNew(STextBlock)
				.Font(FAppStyle::GetFontStyle("BoldFont"))
				.Text(LOCTEXT("LastPushLabel", "Last push"))
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 8)
			[
				SNew(STextBlock)
				.AutoWrapText(true)
				.Text_Lambda([this]()
				{
					if (Watcher->UsesPythonBridge())
					{
						return LOCTEXT("PythonActive", "The Python bridge (tir_bridge.py) is handling pushes; untick \"Use Python bridge instead\" to use the plugin.");
					}
					if (!Watcher->IsTicking())
					{
						return LOCTEXT("NotWatching", "Not watching (the editor was started with -TirBridgeNoWatch).");
					}
					return Watcher->LastPushStatus().IsEmpty()
						? LOCTEXT("Waiting", "Waiting for a push from Tír (Send to Unreal).")
						: FText::FromString(Watcher->LastPushStatus());
				})
			]

			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 8)
			[
				SNew(SHorizontalBox)
				+ SHorizontalBox::Slot().AutoWidth()
				[
					SNew(SButton)
					.Text(LOCTEXT("PullNow", "Pull to Tír"))
					.ToolTipText(LOCTEXT("PullNowTip", "Export this landscape's heights into the bridge folder now. Tír's Unreal Landscape In node reads them on its next cook."))
					.OnClicked_Lambda([this]()
					{
						Watcher->PullNow();
						return FReply::Handled();
					})
				]
				+ SHorizontalBox::Slot().AutoWidth().Padding(6, 0, 0, 0)
				[
					SNew(SButton)
					.Text(LOCTEXT("RebuildFoliage", "Rebuild foliage"))
					.ToolTipText(LOCTEXT("RebuildFoliageTip", "Place Tír's foliage again with the meshes chosen in /Game/Tir/TirSetup."))
					.OnClicked_Lambda([]()
					{
						TirBridge::FRunLog Log;
						FTirInstancedFoliageImporter::RebuildAll(Log);
						return FReply::Handled();
					})
				]
				+ SHorizontalBox::Slot().AutoWidth().VAlign(VAlign_Center).Padding(16, 0, 0, 0)
				[
					SNew(SCheckBox)
					.IsChecked_Lambda([this]() { return Watcher->UsesPythonBridge() ? ECheckBoxState::Checked : ECheckBoxState::Unchecked; })
					.OnCheckStateChanged_Lambda([this](ECheckBoxState State) { Watcher->SetUsePythonBridge(State == ECheckBoxState::Checked); })
					.ToolTipText(LOCTEXT("UsePythonTip", "Stop the plugin and let Tír's tir_bridge.py import pushes instead (the fallback)."))
					[
						SNew(STextBlock).Text(LOCTEXT("UsePython", "Use Python bridge instead"))
					]
				]
			]

			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 2)
			[
				SNew(STextBlock)
				.Font(FAppStyle::GetFontStyle("BoldFont"))
				.Text(LOCTEXT("SetupLabel", "Materials and meshes"))
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 4)
			[
				SNew(STextBlock)
				.AutoWrapText(true)
				.ColorAndOpacity(FSlateColor::UseSubduedForeground())
				.Text_Lambda([this]() { return SetupLabel(); })
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 4)
			[
				SNew(SWrapBox)
				.UseAllottedSize(true)
				.InnerSlotPadding(FVector2D(6.0, 4.0))
				+ SWrapBox::Slot()
				[
					SNew(SButton)
					.Text(LOCTEXT("SearchFolders", "Search folders"))
					.ToolTipText(LOCTEXT("SearchFoldersTip", "Look through the search folders (/Game/Fab by default) for grass, rock and snow surfaces and for trees, bushes and rocks, and put what fits into the empty slots as guesses. Slots you confirmed are never changed."))
					.OnClicked(this, &STirBridgePanel::SearchFolders)
				]
				+ SWrapBox::Slot()
				[
					SNew(SButton)
					.Text(LOCTEXT("ApplyToLevel", "Apply to level"))
					.ToolTipText(LOCTEXT("ApplyToLevelTip", "Rebuild the landscape material and the foliage from the slots as they are now, without a new push from Tír."))
					.OnClicked(this, &STirBridgePanel::ApplyToLevel)
				]
				+ SWrapBox::Slot()
				[
					SNew(SButton)
					.Text(LOCTEXT("SeparateSetup", "Use a separate set-up for this landscape"))
					.ToolTipText(LOCTEXT("SeparateSetupTip", "Copy the project's set-up for the selected landscape only, so its materials and meshes can differ from other landscapes'."))
					.OnClicked(this, &STirBridgePanel::SeparateSetup)
				]
				+ SWrapBox::Slot()
				[
					SNew(SButton)
					.Text(LOCTEXT("CheckSettings", "Check settings"))
					.ToolTipText(LOCTEXT("CheckSettingsTip", "Check the project settings that skinned (animated) trees need: Nanite foliage, DirectX 12 and Shader Model 6."))
					.OnClicked(this, &STirBridgePanel::CheckSettings)
				]
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 4)
			[
				SNew(STextBlock)
				.AutoWrapText(true)
				.Visibility_Lambda([this]() { return ActionStatus.IsEmpty() ? EVisibility::Collapsed : EVisibility::Visible; })
				.Text_Lambda([this]() { return ActionStatus; })
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 6)
			[
				SNew(SBorder)
				.BorderImage(FAppStyle::GetBrush("ToolPanel.DarkGroupBorder"))
				.Padding(6.0f)
				.Visibility_Lambda([this]() { return ShowSettings() ? EVisibility::Visible : EVisibility::Collapsed; })
				[
					SNew(SHorizontalBox)
					+ SHorizontalBox::Slot().FillWidth(1.0f).VAlign(VAlign_Center)
					[
						SNew(STextBlock)
						.AutoWrapText(true)
						.Text_Lambda([this]() { return SettingsText(); })
					]
					+ SHorizontalBox::Slot().AutoWidth().VAlign(VAlign_Center).Padding(6, 0, 0, 0)
					[
						SNew(SButton)
						.Text(LOCTEXT("FixSettings", "Fix"))
						.ToolTipText(LOCTEXT("FixSettingsTip", "Write the missing settings into this project's Config/DefaultEngine.ini (the rest of the file is kept). Restart the editor afterwards."))
						.IsEnabled_Lambda([this]() { return !Settings.IsOk(); })
						.OnClicked(this, &STirBridgePanel::FixSettings)
					]
				]
			]
			+ SVerticalBox::Slot().FillHeight(1.0f)
			[
				SNew(SSplitter)
				.Orientation(Orient_Vertical)
				+ SSplitter::Slot().Value(0.65f)
				[
					SNew(SVerticalBox)
					+ SVerticalBox::Slot().AutoHeight()
					[
						SNew(STextBlock)
						.AutoWrapText(true)
						.Visibility_Lambda([this]() { return Shown.IsValid() ? EVisibility::Collapsed : EVisibility::Visible; })
						.Text(LOCTEXT("NoSetup", "No Tír set-up in this project yet. Press Search folders, or push from Tír: either makes /Game/Tir/TirSetup."))
					]
					+ SVerticalBox::Slot().FillHeight(1.0f)
					[
						Details.ToSharedRef()
					]
				]
				+ SSplitter::Slot().Value(0.35f)
				[
					SNew(SVerticalBox)
					+ SVerticalBox::Slot().AutoHeight().Padding(0, 4, 0, 2)
					[
						SNew(STextBlock)
						.Font(FAppStyle::GetFontStyle("BoldFont"))
						.Text(LOCTEXT("LogLabel", "Push status log"))
					]
					+ SVerticalBox::Slot().FillHeight(1.0f)
					[
						SNew(SBorder)
						.BorderImage(FAppStyle::GetBrush("ToolPanel.DarkGroupBorder"))
						[
							SAssignNew(List, SListView<TSharedPtr<FString>>)
							.ListItemsSource(&Lines)
							.OnGenerateRow(this, &STirBridgePanel::MakeRow)
							.SelectionMode(ESelectionMode::Single)
						]
					]
				]
			]
		]
	];
	Refresh();
}

STirBridgePanel::~STirBridgePanel()
{
	if (Watcher)
	{
		Watcher->OnChanged().Remove(ChangedHandle);
	}
	USelection::SelectionChangedEvent.Remove(SelectionHandle);
}

void STirBridgePanel::Refresh()
{
	// A push may have made the set-up.
	RefreshSetup();
	Lines.Reset();
	for (const FString& Line : Watcher->History())
	{
		Lines.Add(MakeShared<FString>(Line));
	}
	if (List.IsValid())
	{
		List->RequestListRefresh();
		if (!Lines.IsEmpty())
		{
			List->RequestScrollIntoView(Lines.Last());
		}
	}
}

TSharedRef<ITableRow> STirBridgePanel::MakeRow(TSharedPtr<FString> Line, const TSharedRef<STableViewBase>& Owner)
{
	return SNew(STableRow<TSharedPtr<FString>>, Owner)
		[
			SNew(STextBlock).Text(FText::FromString(*Line)).AutoWrapText(true)
		];
}

void STirBridgePanel::RefreshSetup()
{
	UTirSetup* Own = UTirSetup::FindOverride(TirBridge::ChosenLandscape());
	UTirSetup* Setup = Own ? Own : UTirSetup::FindProject();
	bShownIsOwn = Own != nullptr;
	if (Setup != Shown.Get())
	{
		Shown = Setup;
		Details->SetObject(Setup);
	}
	bSkinned = Setup && Setup->HasSkinnedAsset();
	if (ShowSettings())
	{
		Settings = FTirProjectSettingsStatus::Check();
	}
}

void STirBridgePanel::OnSelectionChanged(UObject*)
{
	RefreshSetup();
}

void STirBridgePanel::OnSetupEdited(const FPropertyChangedEvent&)
{
	// Each finished edit is saved, so the next push (or Apply to level) reads it.
	TirBridge::FRunLog Log;
	UTirSetup::SaveSetup(Shown.Get(), Log);
	RefreshSetup();
}

bool STirBridgePanel::ShowSettings() const
{
	return bSettingsAsked || bSkinned;
}

FText STirBridgePanel::SetupLabel() const
{
	const UTirSetup* Setup = Shown.Get();
	if (!Setup)
	{
		return LOCTEXT("SetupNone", "Pick the material each Tír layer takes its textures from, and the meshes each foliage layer places.");
	}
	return FText::Format(bShownIsOwn
		? LOCTEXT("SetupOwn", "Set-up: {0} (the selected landscape's own). Untick Guess on a slot when it is right: guesses are not used.")
		: LOCTEXT("SetupProject", "Set-up: {0} (the project's). Untick Guess on a slot when it is right: guesses are not used."),
		FText::FromString(Setup->GetPackage()->GetName()));
}

FText STirBridgePanel::SettingsText() const
{
	auto OnOff = [](bool bOn) { return bOn ? LOCTEXT("SettingOn", "on") : LOCTEXT("SettingOff", "off"); };
	const FText Dx12 = Settings.bDx12ByDefault
		? LOCTEXT("SettingDx12Default", "on (the Default graphics RHI, which is DirectX 12 on Windows 10 and later)")
		: OnOff(Settings.bDx12);
	const FText Have = FText::Format(
		LOCTEXT("SettingsLines", "Skinned (animated) trees need these project settings. Nanite foliage: {0}. DirectX 12: {1}. Shader Model 6: {2}."),
		OnOff(Settings.bNaniteFoliage), Dx12, OnOff(Settings.bSm6));
	FText State = Settings.IsOk()
		? (Settings.bNaniteFoliageRunning ? LOCTEXT("SettingsOk", "All set.")
										  : LOCTEXT("SettingsRestart", "All set in the project file; restart the editor for them to take effect."))
		: LOCTEXT("SettingsFix", "Press Fix to set them.");
	if (!SettingsStatus.IsEmpty())
	{
		State = SettingsStatus;
	}
	return FText::Format(LOCTEXT("SettingsAll", "{0} {1}"), Have, State);
}

FReply STirBridgePanel::SearchFolders()
{
	TirBridge::FRunLog Log;
	UTirSetup* Setup = UTirSetup::Active(TirBridge::ChosenLandscape(), GetDefault<UTirBridgeSettings>()->bSaveAssets, Log);
	if (!Setup)
	{
		ActionStatus = FText::Format(LOCTEXT("SetupNotMade", "{0} could not be made."), FText::FromString(UTirSetup::ProjectPath));
		return FReply::Handled();
	}
	const TArray<FString> Changed = Setup->SearchFolderGuesses(Log);
	UTirSetup::SaveSetup(Setup, Log);
	ActionStatus = Changed.IsEmpty()
		? FText::Format(LOCTEXT("SearchNothing", "Search folders: nothing new in {0}. Slots you confirmed are never changed."),
			FText::FromString(FString::Join(Setup->SearchFolders, TEXT(", "))))
		: FText::Format(LOCTEXT("SearchDone", "Search folders: guessed {0}. Check them below, untick Guess when right, then press Apply to level."),
			FText::FromString(FString::Join(Changed, TEXT(", "))));
	RefreshSetup();
	Details->ForceRefresh();
	return FReply::Handled();
}

FReply STirBridgePanel::ApplyToLevel()
{
	TirBridge::FRunLog Log;
	const FTirApplyResult R = TirBridge::ApplyToLevel(Log);
	FString Text = TEXT("Apply to level: ") + R.Message + TEXT(".");
	if (!R.FoliageEmpty.IsEmpty())
	{
		Text += FString::Printf(TEXT(" Left out (no confirmed meshes): %s."), *FString::Join(R.FoliageEmpty, TEXT(", ")));
	}
	for (const FString& W : R.Warnings)
	{
		Text += LINE_TERMINATOR + W;
	}
	ActionStatus = FText::FromString(Text);
	return FReply::Handled();
}

FReply STirBridgePanel::SeparateSetup()
{
	TirBridge::FRunLog Log;
	FString Error;
	ALandscape* Land = TirBridge::ChosenLandscape();
	const FString Path = TirBridge::UseSeparateSetup(Land, Log, Error);
	ActionStatus = Path.IsEmpty()
		? FText::FromString(Error)
		: FText::Format(LOCTEXT("SeparateDone", "{0} uses its own set-up {1}. Changes there apply to this landscape only."),
			FText::FromString(Land->GetActorLabel()), FText::FromString(Path));
	RefreshSetup();
	return FReply::Handled();
}

FReply STirBridgePanel::CheckSettings()
{
	bSettingsAsked = true;
	SettingsStatus = FText::GetEmpty();
	Settings = FTirProjectSettingsStatus::Check();
	return FReply::Handled();
}

FReply STirBridgePanel::FixSettings()
{
	TArray<FString> Changed;
	FString Error;
	if (!FTirProjectSettingsStatus::Fix(Changed, Error))
	{
		SettingsStatus = FText::FromString(Error);
		return FReply::Handled();
	}
	Settings = FTirProjectSettingsStatus::Check();
	SettingsStatus = Changed.IsEmpty()
		? LOCTEXT("FixNothing", "Nothing was missing.")
		: FText::Format(LOCTEXT("FixDone", "Written to {0}: {1}. Restart the editor for them to take effect."), FText::FromString(Settings.File),
			FText::FromString(FString::Join(Changed, TEXT(", "))));
	return FReply::Handled();
}

#undef LOCTEXT_NAMESPACE

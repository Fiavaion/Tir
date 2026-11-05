// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "STirBridgePanel.h"

#include "HAL/FileManager.h"
#include "HAL/PlatformProcess.h"
#include "Styling/AppStyle.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeWatcher.h"
#include "TirFoliageImporter.h"
#include "Widgets/Input/SButton.h"
#include "Widgets/Input/SCheckBox.h"
#include "Widgets/Layout/SBorder.h"
#include "Widgets/Layout/SBox.h"
#include "Widgets/SBoxPanel.h"
#include "Widgets/Text/STextBlock.h"
#include "Widgets/Views/STableRow.h"

#define LOCTEXT_NAMESPACE "TirBridge"

void STirBridgePanel::Construct(const FArguments&, FTirBridgeWatcher& InWatcher)
{
	Watcher = &InWatcher;
	ChangedHandle = Watcher->OnChanged().AddSP(this, &STirBridgePanel::Refresh);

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
					.ToolTipText(LOCTEXT("RebuildFoliageTip", "Apply the meshes chosen in /Game/Tir/Foliage/TirFoliageLayers to Tír's foliage and generate it again."))
					.OnClicked_Lambda([]()
					{
						TirBridge::FRunLog Log;
						FTirPcgFoliageImporter::RebuildAll(Log);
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
	];
	Refresh();
}

STirBridgePanel::~STirBridgePanel()
{
	if (Watcher)
	{
		Watcher->OnChanged().Remove(ChangedHandle);
	}
}

void STirBridgePanel::Refresh()
{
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

#undef LOCTEXT_NAMESPACE

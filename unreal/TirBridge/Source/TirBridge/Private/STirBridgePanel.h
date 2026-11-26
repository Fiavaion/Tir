// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// The "Tír" tab: where the bridge folder is, how the last push went, every push and pull this session,
// Pull to Tír, the switch to the Python bridge, and the set-up (the materials and meshes Tír's layers use): its
// details, Search folders, Apply to level, a separate set-up for one landscape and the project settings check.
#pragma once

#include "CoreMinimal.h"
#include "TirSetup.h"
#include "Widgets/DeclarativeSyntaxSupport.h"
#include "Widgets/SCompoundWidget.h"
#include "Widgets/Views/SListView.h"

class FTirBridgeWatcher;
class IDetailsView;
class ITableRow;
class STableViewBase;

class STirBridgePanel : public SCompoundWidget
{
public:
	SLATE_BEGIN_ARGS(STirBridgePanel) {}
	SLATE_END_ARGS()

	void Construct(const FArguments& InArgs, FTirBridgeWatcher& InWatcher);
	virtual ~STirBridgePanel() override;

private:
	void Refresh();
	TSharedRef<ITableRow> MakeRow(TSharedPtr<FString> Line, const TSharedRef<STableViewBase>& Owner);

	/** Show the active set-up (the selected landscape's own, else the project's) and the settings check's state. */
	void RefreshSetup();
	void OnSelectionChanged(UObject* Selected);
	void OnSetupEdited(const FPropertyChangedEvent& Event);
	FReply SearchFolders();
	FReply ApplyToLevel();
	FReply SeparateSetup();
	FReply CheckSettings();
	FReply FixSettings();
	/** The settings rows show while the set-up holds a skinned asset, and always after Check settings. */
	bool ShowSettings() const;
	FText SetupLabel() const;
	FText SettingsText() const;

	FTirBridgeWatcher* Watcher = nullptr;
	FDelegateHandle ChangedHandle;
	FDelegateHandle SelectionHandle;
	TSharedPtr<IDetailsView> Details;
	TWeakObjectPtr<UTirSetup> Shown;
	bool bShownIsOwn = false;
	bool bSettingsAsked = false;
	bool bSkinned = false;
	FTirProjectSettingsStatus Settings;
	FText ActionStatus;
	FText SettingsStatus;
	TArray<TSharedPtr<FString>> Lines;
	TSharedPtr<SListView<TSharedPtr<FString>>> List;
};

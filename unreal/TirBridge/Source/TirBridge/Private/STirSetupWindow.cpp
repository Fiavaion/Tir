// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "STirSetupWindow.h"

#include "AssetThumbnail.h"
#include "Engine/SkinnedAsset.h"
#include "Engine/StaticMesh.h"
#include "Framework/Application/SlateApplication.h"
#include "Framework/Docking/TabManager.h"
#include "Landscape.h"
#include "Materials/MaterialInterface.h"
#include "Misc/App.h"
#include "Misc/CommandLine.h"
#include "Misc/Parse.h"
#include "PropertyCustomizationHelpers.h"
#include "Styling/AppStyle.h"
#include "TirBridgeProtocol.h"
#include "TirSetup.h"
#include "Widgets/Input/SButton.h"
#include "Widgets/Input/SCheckBox.h"
#include "Widgets/Layout/SBorder.h"
#include "Widgets/Layout/SBox.h"
#include "Widgets/Layout/SScrollBox.h"
#include "Widgets/SBoxPanel.h"
#include "Widgets/SWindow.h"
#include "Widgets/Text/STextBlock.h"

#define LOCTEXT_NAMESPACE "TirBridge"

namespace
{
	/** The one set-up window: a later push replaces it. */
	TWeakPtr<SWindow> GSetupWindow;

	bool IsMeshClass(const FAssetData& A)
	{
		const UClass* C = FindObject<UClass>(A.AssetClassPath);
		return C && (C->IsChildOf(UStaticMesh::StaticClass()) || C->IsChildOf(USkinnedAsset::StaticClass()));
	}
}

bool STirSetupWindow::CanOpen()
{
	return GIsEditor && !FApp::IsUnattended() && !IsRunningCommandlet() && !GIsAutomationTesting && FSlateApplication::IsInitialized()
		&& !FParse::Param(FCommandLine::Get(), TEXT("TirBridgeNoWatch"));
}

void STirSetupWindow::Open(ALandscape* Landscape, const TArray<FTirSetupAsk>& Asks)
{
	if (!CanOpen() || Asks.IsEmpty())
	{
		return;
	}
	if (const TSharedPtr<SWindow> Old = GSetupWindow.Pin())
	{
		Old->RequestDestroyWindow();
	}
	const TSharedRef<SWindow> Window = SNew(SWindow)
		.Title(LOCTEXT("SetupWindowTitle", "Tír: choose materials and meshes"))
		.ClientSize(FVector2D(640.0, 560.0))
		.SizingRule(ESizingRule::UserSized)
		.SupportsMaximize(false)
		.SupportsMinimize(true);
	Window->SetContent(SNew(STirSetupWindow, Landscape, Asks));
	GSetupWindow = Window;
	if (const TSharedPtr<SWindow> Root = FGlobalTabmanager::Get()->GetRootWindow())
	{
		FSlateApplication::Get().AddWindowAsNativeChild(Window, Root.ToSharedRef());
	}
	else
	{
		FSlateApplication::Get().AddWindow(Window);
	}
}

void STirSetupWindow::Construct(const FArguments&, TWeakObjectPtr<ALandscape> InLandscape, const TArray<FTirSetupAsk>& InAsks)
{
	Landscape = InLandscape;
	Asks = InAsks;
	Thumbnails = MakeShared<FAssetThumbnailPool>(32);
	const TSharedRef<SVerticalBox> List = SNew(SVerticalBox);
	for (int32 I = 0; I < Asks.Num(); ++I)
	{
		const FTirSetupAsk& A = Asks[I];
		const FText What = A.bMaterial
			? LOCTEXT("AskMaterial", "Material layer: its colour, normal and roughness maps come from this material.")
			: FText::Format(LOCTEXT("AskFoliage", "Foliage layer ({0}): placed with these meshes, one picked per plant or rock."), FText::FromString(A.Kind));
		const FText State = A.bGuess ? LOCTEXT("AskGuess", "Found by the folder search: check it.") : LOCTEXT("AskEmpty", "Nothing chosen yet.");
		TSharedPtr<SVerticalBox> Row;
		List->AddSlot().AutoHeight().Padding(0, 0, 0, 12)
		[
			SNew(SVerticalBox)
			+ SVerticalBox::Slot().AutoHeight()
			[
				SNew(STextBlock).Font(FAppStyle::GetFontStyle("BoldFont")).Text(FText::FromString(A.Layer))
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 2, 0, 4)
			[
				SNew(STextBlock).AutoWrapText(true).ColorAndOpacity(FSlateColor::UseSubduedForeground())
				.Text(FText::Format(LOCTEXT("AskLine", "{0} {1}"), What, State))
			]
			+ SVerticalBox::Slot().AutoHeight()
			[
				SAssignNew(Row, SVerticalBox)
				.IsEnabled_Lambda([this, I]() { return Asks.IsValidIndex(I) && !Asks[I].bLeaveEmpty; })
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 4, 0, 0)
			[
				SNew(SCheckBox)
				.IsChecked_Lambda([this, I]() { return Asks.IsValidIndex(I) && Asks[I].bLeaveEmpty ? ECheckBoxState::Checked : ECheckBoxState::Unchecked; })
				.OnCheckStateChanged_Lambda([this, I](ECheckBoxState State)
				{
					if (Asks.IsValidIndex(I))
					{
						Asks[I].bLeaveEmpty = State == ECheckBoxState::Checked;
					}
				})
				.ToolTipText(A.bMaterial
					? LOCTEXT("UseTirTexturesTip", "Keep Tír's own textures for this layer. It is not asked about again; change it any time in the Tír tab.")
					: LOCTEXT("LeaveOutTip", "Place no meshes for this layer. It is not asked about again; change it any time in the Tír tab."))
				[
					SNew(STextBlock).Text(A.bMaterial ? LOCTEXT("UseTirTextures", "Use Tír's textures") : LOCTEXT("LeaveOut", "Leave this layer out"))
				]
			]
		];
		Rows.Add(Row);
		RebuildRow(I);
	}

	ChildSlot
	[
		SNew(SBorder)
		.BorderImage(FAppStyle::GetBrush("ToolPanel.GroupBorder"))
		.Padding(12.0f)
		[
			SNew(SVerticalBox)
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 0, 0, 10)
			[
				SNew(STextBlock)
				.AutoWrapText(true)
				.Text(LOCTEXT("SetupIntro", "Tír sent these layers, but no material or meshes are chosen for them yet, so they use Tír's own "
					"textures or are left without foliage. The pickers hold what the folder search found in your project. Change any "
					"that are wrong, or tick Use Tír's textures / Leave this layer out, then press Use these. Your choices are kept for "
					"every later push, and these layers are not asked about again."))
			]
			+ SVerticalBox::Slot().FillHeight(1.0f)
			[
				SNew(SScrollBox)
				+ SScrollBox::Slot()
				[
					List
				]
			]
			+ SVerticalBox::Slot().AutoHeight().Padding(0, 8, 0, 8)
			[
				SNew(STextBlock).AutoWrapText(true).Text_Lambda([this]() { return Status; })
			]
			+ SVerticalBox::Slot().AutoHeight().HAlign(HAlign_Right)
			[
				SNew(SHorizontalBox)
				+ SHorizontalBox::Slot().AutoWidth()
				[
					SNew(SButton)
					.ButtonStyle(FAppStyle::Get(), "PrimaryButton")
					.Text(LOCTEXT("UseThese", "Use these"))
					.ToolTipText(LOCTEXT("UseTheseTip", "Keep these choices for every layer listed (they stop being guesses; an empty picker counts as none), save the set-up and rebuild the landscape material and foliage. A layer you set in the Tír tab meanwhile keeps that choice."))
					.OnClicked(this, &STirSetupWindow::UseThese)
				]
				+ SHorizontalBox::Slot().AutoWidth().Padding(8, 0, 0, 0)
				[
					SNew(SButton)
					.Text(LOCTEXT("Later", "Later"))
					.ToolTipText(LOCTEXT("LaterTip", "Close this window. You can choose them any time in the Tír tab."))
					.OnClicked(this, &STirSetupWindow::Later)
				]
			]
		]
	];
}

void STirSetupWindow::RebuildRow(int32 Index)
{
	if (!Rows.IsValidIndex(Index) || !Rows[Index].IsValid())
	{
		return;
	}
	const TSharedPtr<SVerticalBox>& Row = Rows[Index];
	Row->ClearChildren();
	const FTirSetupAsk& A = Asks[Index];
	// A material layer has one picker; a foliage layer one per mesh and an empty one to add another.
	const int32 Pickers = A.bMaterial ? 1 : A.Choices.Num() + 1;
	for (int32 C = 0; C < Pickers; ++C)
	{
		Row->AddSlot().AutoHeight().Padding(0, 0, 0, 2)[MakePicker(Index, C)];
	}
}

TSharedRef<SWidget> STirSetupWindow::MakePicker(int32 Index, int32 Choice)
{
	const bool bMaterial = Asks[Index].bMaterial;
	return SNew(SObjectPropertyEntryBox)
		.AllowedClass(bMaterial ? UMaterialInterface::StaticClass() : UObject::StaticClass())
		.ThumbnailPool(Thumbnails)
		.AllowCreate(false)
		.ObjectPath_Lambda([this, Index, Choice]()
		{
			return Asks.IsValidIndex(Index) && Asks[Index].Choices.IsValidIndex(Choice) ? Asks[Index].Choices[Choice].ToString() : FString();
		})
		.OnShouldFilterAsset_Lambda([bMaterial](const FAssetData& A) { return !bMaterial && !IsMeshClass(A); })
		.OnObjectChanged_Lambda([this, Index, Choice](const FAssetData& A)
		{
			if (!Asks.IsValidIndex(Index))
			{
				return;
			}
			TArray<FSoftObjectPath>& Choices = Asks[Index].Choices;
			if (!A.IsValid())
			{
				if (Choices.IsValidIndex(Choice))
				{
					Choices.RemoveAt(Choice);
				}
			}
			else if (Choices.IsValidIndex(Choice))
			{
				Choices[Choice] = A.GetSoftObjectPath();
			}
			else
			{
				Choices.Add(A.GetSoftObjectPath());
			}
			if (!Asks[Index].bMaterial)
			{
				// Not from inside the picker's own callback: the row is rebuilt on the next frame.
				RegisterActiveTimer(0.0f, FWidgetActiveTimerDelegate::CreateLambda([this, Index](double, float)
				{
					RebuildRow(Index);
					return EActiveTimerReturnType::Stop;
				}));
			}
		});
}

FReply STirSetupWindow::UseThese()
{
	TirBridge::FRunLog Log;
	const FTirApplyResult R = TirBridge::UseChoices(Landscape.Get(), Asks, Log);
	if (R.bOk && R.Skipped.IsEmpty())
	{
		if (const TSharedPtr<SWindow> Window = FSlateApplication::Get().FindWidgetWindow(AsShared()))
		{
			Window->RequestDestroyWindow();
		}
		return FReply::Handled();
	}
	FString Text = R.Message;
	if (!R.Skipped.IsEmpty())
	{
		Text = FString::Printf(TEXT("Not changed, because they were set in the Tir tab meanwhile: %s. "), *FString::Join(R.Skipped, TEXT(", "))) + Text;
	}
	for (const FString& W : R.Warnings)
	{
		Text += TEXT("\n") + W;
	}
	Status = FText::FromString(Text);
	return FReply::Handled();
}

FReply STirSetupWindow::Later()
{
	if (const TSharedPtr<SWindow> Window = FSlateApplication::Get().FindWidgetWindow(AsShared()))
	{
		Window->RequestDestroyWindow();
	}
	return FReply::Handled();
}

#undef LOCTEXT_NAMESPACE
